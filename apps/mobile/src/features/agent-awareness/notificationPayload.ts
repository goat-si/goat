import { ChannelAttentionTarget } from "@goat2/contracts/channel-bot-attention";
import * as Schema from "effect/Schema";

import { type Doorbell, doorbellFromNotification } from "./doorbell";

const decodeBotAttentionTarget = Schema.is(ChannelAttentionTarget);

export function botAttentionTargetFromResponse(response: unknown): ChannelAttentionTarget | null {
  const data = dataFromNotificationResponse(response);
  if (data?.kind !== "goat-bot-attention") return null;
  return decodeBotAttentionTarget(data) ? data : null;
}

function dataFromNotificationResponse(response: unknown): Record<string, unknown> | null {
  if (typeof response !== "object" || response === null) {
    return null;
  }
  const notification = (response as { readonly notification?: unknown }).notification;
  if (typeof notification !== "object" || notification === null) {
    return null;
  }
  const request = (notification as { readonly request?: unknown }).request;
  if (typeof request !== "object" || request === null) {
    return null;
  }
  const content = (request as { readonly content?: unknown }).content;
  if (typeof content !== "object" || content === null) {
    return null;
  }
  const data = (content as { readonly data?: unknown }).data;
  return typeof data === "object" && data !== null ? (data as Record<string, unknown>) : null;
}

function identifierFromNotificationResponse(response: unknown): string | null {
  if (typeof response !== "object" || response === null) {
    return null;
  }
  const notification = (response as { readonly notification?: unknown }).notification;
  if (typeof notification !== "object" || notification === null) {
    return null;
  }
  const request = (notification as { readonly request?: unknown }).request;
  if (typeof request !== "object" || request === null) {
    return null;
  }
  const identifier = (request as { readonly identifier?: unknown }).identifier;
  return typeof identifier === "string" ? identifier : null;
}

function encodeThreadDeepLink(input: {
  readonly environmentId: string;
  readonly threadId: string;
}): string | null {
  if (input.environmentId.length === 0 || input.threadId.length === 0) {
    return null;
  }
  try {
    return `/threads/${encodeURIComponent(input.environmentId)}/${encodeURIComponent(input.threadId)}`;
  } catch {
    return null;
  }
}

function normalizeThreadDeepLink(value: string): string | null {
  if (
    value.trim() !== value ||
    value.startsWith("//") ||
    value.includes("?") ||
    value.includes("#")
  ) {
    return null;
  }

  const parts = value.split("/");
  if (parts.length !== 4 || parts[0] !== "" || parts[1] !== "threads") {
    return null;
  }

  try {
    return encodeThreadDeepLink({
      environmentId: decodeURIComponent(parts[2] ?? ""),
      threadId: decodeURIComponent(parts[3] ?? ""),
    });
  } catch {
    return null;
  }
}

export function threadDeepLinkOnScreen(pathname: string): string | null {
  const match = /^\/threads\/([^/]+)\/([^/]+)(?:\/|$)/.exec(pathname);
  if (!match?.[1] || !match[2]) {
    return null;
  }
  return `/threads/${match[1]}/${match[2]}`;
}

export function extractAgentNotificationDeepLink(response: unknown): string | null {
  const data = dataFromNotificationResponse(response);
  const deepLink = data?.deepLink;
  if (typeof deepLink === "string") {
    const normalizedDeepLink = normalizeThreadDeepLink(deepLink);
    if (normalizedDeepLink) {
      return normalizedDeepLink;
    }
  }

  const environmentId = data?.environmentId;
  const threadId = data?.threadId;
  if (typeof environmentId === "string" && typeof threadId === "string") {
    return encodeThreadDeepLink({ environmentId, threadId });
  }
  return null;
}

export function routeAgentNotificationResponseOnce(input: {
  readonly handledResponseIds: Set<string>;
  readonly response: unknown;
  readonly navigate: (deepLink: string) => void;
  readonly resolveBotTarget?: (target: ChannelAttentionTarget) => Promise<string | null>;
  /** Where a tapped Pen push doorbell opens (see doorbellTapRoute). */
  readonly routeDoorbell?: (doorbell: Doorbell) => Promise<string | null>;
}): void | Promise<void> {
  const responseId = identifierFromNotificationResponse(input.response);
  if (responseId && input.handledResponseIds.has(responseId)) {
    return;
  }
  const doorbell = doorbellFromNotification(input.response);
  if (doorbell !== null && input.routeDoorbell !== undefined) {
    if (responseId) rememberResponse(input.handledResponseIds, responseId);
    return input
      .routeDoorbell(doorbell)
      .then((link) => {
        if (link !== null) input.navigate(link);
      })
      .catch((cause) => {
        if (responseId) input.handledResponseIds.delete(responseId);
        throw cause;
      });
  }
  const target = botAttentionTargetFromResponse(input.response);
  if (target !== null && input.resolveBotTarget !== undefined) {
    if (responseId) rememberResponse(input.handledResponseIds, responseId);
    return input
      .resolveBotTarget(target)
      .then((link) => {
        if (link !== null) input.navigate(link);
      })
      .catch((cause) => {
        if (responseId) input.handledResponseIds.delete(responseId);
        throw cause;
      });
  }
  const deepLink = extractAgentNotificationDeepLink(input.response);
  if (deepLink) {
    input.navigate(deepLink);
  }
  if (responseId) {
    rememberResponse(input.handledResponseIds, responseId);
  }
}

function rememberResponse(ids: Set<string>, id: string) {
  ids.add(id);
  if (ids.size > 128) {
    const oldest = ids.values().next().value;
    if (oldest !== undefined) ids.delete(oldest);
  }
}
