/**
 * Phase 1 push doorbells & N-2 silent dismiss pushes: opaque, content-free pushes.
 *
 * Alert doorbell:
 *   { v: 1, kind: "bot_reply" | "needs_you" | "turn_completed" | "turn_failed", eventId, threadId?, botId?, environmentId? }
 *
 * Silent dismiss (APNs badge-only or FCM data-only):
 *   { v: 1, kind: "dismiss", eventId, threadId, requestId?, environmentId?, badge?, sequence? }
 *
 * FCM data messages deliver every value as a string, so `v`, `badge`, and `sequence` may arrive as strings.
 * On iOS, `expo-notifications` puts direct APNs payloads under `request.trigger.payload` (because
 * `request.content.data` only reads `userInfo["body"]`), so notification helpers inspect all payload candidates.
 */
export type DoorbellKind = "bot_reply" | "needs_you" | "turn_completed" | "turn_failed";

export interface Doorbell {
  readonly v: 1;
  readonly kind: DoorbellKind;
  readonly eventId: string;
  readonly threadId?: string;
  readonly botId?: string;
  readonly environmentId?: string;
}

export interface SilentDismissPush {
  readonly v: 1;
  readonly kind: "dismiss";
  readonly eventId: string;
  readonly threadId: string;
  readonly requestId?: string;
  readonly environmentId?: string;
  readonly badgeCount?: number;
  readonly sequence?: number;
}

const MAX_ID_LENGTH = 256;
const MAX_BADGE_COUNT = 1_000_000;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function optionalId(value: unknown): string | undefined {
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_ID_LENGTH) return undefined;
  // Routes and suppression URI-encode ids; a lone surrogate would throw there.
  try {
    encodeURIComponent(value);
  } catch {
    return undefined;
  }
  return value;
}

function parseNonNegativeInt(value: unknown, max: number): number | undefined {
  if (typeof value === "number") {
    return Number.isSafeInteger(value) && value >= 0 && value <= max ? value : undefined;
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!/^\d+$/.test(trimmed)) return undefined;
    const parsed = Number(trimmed);
    return Number.isSafeInteger(parsed) && parsed >= 0 && parsed <= max ? parsed : undefined;
  }
  return undefined;
}

export function decodeDoorbell(value: unknown): Doorbell | null {
  if (!isRecord(value)) return null;
  if (value.v !== 1 && value.v !== "1") return null;
  if (
    value.kind !== "bot_reply" &&
    value.kind !== "needs_you" &&
    value.kind !== "turn_completed" &&
    value.kind !== "turn_failed"
  ) {
    return null;
  }
  const eventId = optionalId(value.eventId);
  if (eventId === undefined) return null;
  const threadId = optionalId(value.threadId);
  const botId = optionalId(value.botId);
  const environmentId = optionalId(value.environmentId);
  return {
    v: 1,
    kind: value.kind,
    eventId,
    ...(threadId === undefined ? {} : { threadId }),
    ...(botId === undefined ? {} : { botId }),
    ...(environmentId === undefined ? {} : { environmentId }),
  };
}

export function decodeSilentDismissPush(
  value: unknown,
  fallbackBadge?: unknown,
): SilentDismissPush | null {
  if (!isRecord(value)) return null;
  if (value.v !== 1 && value.v !== "1") return null;
  if (value.kind !== "dismiss") return null;
  const eventId = optionalId(value.eventId);
  const threadId = optionalId(value.threadId);
  if (eventId === undefined || threadId === undefined) return null;
  const requestId = optionalId(value.requestId);
  const environmentId = optionalId(value.environmentId);
  const aps = isRecord(value.aps) ? value.aps : undefined;
  const badgeCount =
    parseNonNegativeInt(value.badge, MAX_BADGE_COUNT) ??
    parseNonNegativeInt(value.badgeCount, MAX_BADGE_COUNT) ??
    parseNonNegativeInt(aps?.badge, MAX_BADGE_COUNT) ??
    parseNonNegativeInt(fallbackBadge, MAX_BADGE_COUNT);
  const sequence =
    parseNonNegativeInt(value.sequence, Number.MAX_SAFE_INTEGER) ??
    parseNonNegativeInt(value.seq, Number.MAX_SAFE_INTEGER);
  return {
    v: 1,
    kind: "dismiss",
    eventId,
    threadId,
    ...(requestId === undefined ? {} : { requestId }),
    ...(environmentId === undefined ? {} : { environmentId }),
    ...(badgeCount === undefined ? {} : { badgeCount }),
    ...(sequence === undefined ? {} : { sequence }),
  };
}

function child(value: unknown, key: string): unknown {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
}

/**
 * All payload dictionary candidates on an expo Notification or NotificationResponse, in priority order:
 * 1. `request.content.data` (local notifications, Expo push, Android direct FCM)
 * 2. `request.trigger.payload` (iOS direct APNs `userInfo`)
 * 3. `request.trigger.remoteMessage.data` (Android FCM trigger fallback)
 */
export function notificationDataCandidates(value: unknown): ReadonlyArray<Record<string, unknown>> {
  const notification = child(value, "notification") ?? value;
  const request = child(notification, "request");
  const contentData = child(child(request, "content"), "data");
  const trigger = child(request, "trigger");
  const triggerPayload = child(trigger, "payload");
  const remoteData = child(child(trigger, "remoteMessage"), "data");
  const candidates: Array<Record<string, unknown>> = [];
  if (isRecord(contentData)) candidates.push(contentData);
  if (isRecord(triggerPayload) && triggerPayload !== contentData) candidates.push(triggerPayload);
  if (isRecord(remoteData) && remoteData !== contentData && remoteData !== triggerPayload) {
    candidates.push(remoteData);
  }
  return candidates;
}

/** The primary data object of an expo Notification, or of a NotificationResponse wrapping one. */
export function notificationData(value: unknown): unknown {
  const notification = child(value, "notification") ?? value;
  const request = child(notification, "request");
  const contentData = child(child(request, "content"), "data");
  for (const candidate of notificationDataCandidates(value)) {
    if (Object.keys(candidate).length > 0) return candidate;
  }
  return contentData;
}

export function doorbellFromNotification(value: unknown): Doorbell | null {
  for (const candidate of notificationDataCandidates(value)) {
    const decoded = decodeDoorbell(candidate);
    if (decoded !== null) return decoded;
  }
  return null;
}

export function silentDismissFromNotification(value: unknown): SilentDismissPush | null {
  const notification = child(value, "notification") ?? value;
  const contentBadge = child(child(child(notification, "request"), "content"), "badge");
  for (const candidate of notificationDataCandidates(value)) {
    const decoded = decodeSilentDismissPush(candidate, contentBadge);
    if (decoded !== null) return decoded;
  }
  return null;
}

export const BOT_HOME_ROUTE = "/bot";
export const NEEDS_YOU_ROUTE = "/decisions";

export function threadRoute(environmentId: string, threadId: string): string {
  return `/threads/${encodeURIComponent(environmentId)}/${encodeURIComponent(threadId)}`;
}

/**
 * Where a tapped doorbell opens: straight into its conversation. When the alert names a machine paired on this phone
 * and a thread, a reply from the GOAT Bot conversation this phone chats with opens that chat (botChat), and anything
 * else (a finished or failed turn, an ask, another bot's reply) opens the thread itself. Without them a needs_you
 * opens Needs You, which lists the open asks after it syncs, and anything else opens Bot Home.
 */
export function doorbellTapRoute(
  doorbell: Doorbell,
  options: {
    readonly isKnownEnvironment: (environmentId: string) => boolean;
    /** The GOAT Bot conversation the bot chat (/bot) shows on this phone, if any. */
    readonly botChat?: { readonly environmentId: string; readonly threadId: string } | null;
  },
): string {
  if (
    doorbell.environmentId !== undefined &&
    doorbell.threadId !== undefined &&
    options.isKnownEnvironment(doorbell.environmentId)
  ) {
    const chat = options.botChat;
    if (chat != null && chat.environmentId === doorbell.environmentId && chat.threadId === doorbell.threadId) {
      return BOT_HOME_ROUTE;
    }
    return threadRoute(doorbell.environmentId, doorbell.threadId);
  }
  return doorbell.kind === "needs_you" ? NEEDS_YOU_ROUTE : BOT_HOME_ROUTE;
}
