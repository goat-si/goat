import type { Notification, NotificationBehavior } from "expo-notifications";

import {
  decodeDoorbell,
  decodeSilentDismissPush,
  notificationDataCandidates,
  silentDismissFromNotification,
  threadRoute,
} from "./doorbell";
import { extractAgentNotificationDeepLink } from "./notificationPayload";
import type { FatigueDecision, NotificationFatiguePolicy } from "./notificationFatiguePolicy";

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
 * Whether an alert that arrives while the app is open stays silent:
 * - A silent `dismiss` push is ALWAYS suppressed (never banner, list, or sound), regardless of app state.
 * - A bot reply, turn completion/failure, or needs_you for the exact thread the person is looking at
 *   (same machine and thread) is silenced.
 * - A needs_you is also silenced when the person is already viewing the Inbox (/decisions or Home
 *   Inbox tab), where waiting asks appear live.
 * - Replies, turn updates, or asks for other threads, or that do not name their machine, still show.
 */
export function shouldSuppressForegroundAlert(input: {
  readonly appActive: boolean;
  readonly threadOnScreen: string | null;
  readonly onInboxScreen?: boolean;
  readonly data: unknown;
}): boolean {
  if (isSilentDismissPayload(input.data)) return true;
  if (!input.appActive) return false;
  const doorbell = decodeDoorbell(input.data);
  if (doorbell !== null) {
    if (doorbell.kind === "needs_you" && input.onInboxScreen === true) {
      return true;
    }
    if (
      input.threadOnScreen !== null &&
      doorbell.threadId !== undefined &&
      doorbell.environmentId !== undefined
    ) {
      return threadRoute(doorbell.environmentId, doorbell.threadId) === input.threadOnScreen;
    }
    return false;
  }
  if (typeof input.data === "object" && input.data !== null) {
    const kind = (input.data as Record<string, unknown>).kind;
    if (kind === "needs_you") {
      if (input.onInboxScreen === true) return true;
      const target = extractAgentNotificationDeepLink({ notification: { request: { content: { data: input.data } } } });
      return input.threadOnScreen !== null && target !== null && target === input.threadOnScreen;
    }
  }
  if (input.threadOnScreen === null) return false;
  const target = extractAgentNotificationDeepLink({ notification: { request: { content: { data: input.data } } } });
  return target !== null && target === input.threadOnScreen;
}

export function foregroundNotificationBehavior(
  notification: Notification,
  threadOnScreen: string | null,
  appActive = true,
  onInboxScreen = false,
  fatigue?: Pick<NotificationFatiguePolicy, "evaluate">,
): NotificationBehavior {
  if (silentDismissFromNotification(notification) !== null) return SUPPRESS;
  const candidates = notificationDataCandidates(notification);
  if (candidates.length === 0) return SHOW;
  for (const data of candidates) {
    if (
      shouldSuppressForegroundAlert({
        appActive,
        threadOnScreen,
        onInboxScreen,
        data,
      })
    ) {
      return SUPPRESS;
    }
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
