/**
 * Phase 1 push doorbells: an opaque, content-free push that only says "something happened". The payload carries no
 * message text; on tap the app opens the screen and refreshes live state over the paired (E2EE) channel.
 *
 *   { v: 1, kind: "bot_reply" | "needs_you" | "turn_completed" | "turn_failed", eventId, threadId?, botId?, environmentId? }
 *
 * FCM data messages deliver every value as a string, so `v` may arrive as "1".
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

const MAX_ID_LENGTH = 256;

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

export function decodeDoorbell(value: unknown): Doorbell | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const data = value as Record<string, unknown>;
  if (data.v !== 1 && data.v !== "1") return null;
  if (
    data.kind !== "bot_reply" &&
    data.kind !== "needs_you" &&
    data.kind !== "turn_completed" &&
    data.kind !== "turn_failed"
  ) {
    return null;
  }
  const eventId = optionalId(data.eventId);
  if (eventId === undefined) return null;
  const threadId = optionalId(data.threadId);
  const botId = optionalId(data.botId);
  const environmentId = optionalId(data.environmentId);
  return {
    v: 1,
    kind: data.kind,
    eventId,
    ...(threadId === undefined ? {} : { threadId }),
    ...(botId === undefined ? {} : { botId }),
    ...(environmentId === undefined ? {} : { environmentId }),
  };
}

function child(value: unknown, key: string): unknown {
  return typeof value === "object" && value !== null ? (value as Record<string, unknown>)[key] : undefined;
}

/** The data object of an expo Notification, or of a NotificationResponse wrapping one. */
export function notificationData(value: unknown): unknown {
  const notification = child(value, "notification") ?? value;
  return child(child(child(notification, "request"), "content"), "data");
}

export function doorbellFromNotification(value: unknown): Doorbell | null {
  return decodeDoorbell(notificationData(value));
}

export const BOT_HOME_ROUTE = "/bot";
export const NEEDS_YOU_ROUTE = "/decisions";

export function threadRoute(environmentId: string, threadId: string): string {
  return `/threads/${encodeURIComponent(environmentId)}/${encodeURIComponent(threadId)}`;
}

/**
 * Where a tapped doorbell opens. A bot reply or turn completion/failure opens its thread when the environment is
 * paired on this phone; every needs_you opens Needs You, which lists the open asks after it syncs. Anything the phone
 * cannot resolve yet (an opaque event id only, or a machine it does not know) opens Bot Home.
 */
export function doorbellTapRoute(
  doorbell: Doorbell,
  options: { readonly isKnownEnvironment: (environmentId: string) => boolean },
): string {
  if (doorbell.kind === "needs_you") return NEEDS_YOU_ROUTE;
  if (
    doorbell.environmentId !== undefined &&
    doorbell.threadId !== undefined &&
    options.isKnownEnvironment(doorbell.environmentId)
  ) {
    return threadRoute(doorbell.environmentId, doorbell.threadId);
  }
  return BOT_HOME_ROUTE;
}
