import * as DateTime from "effect/DateTime";
import { ProviderInstanceId, RunId, ThreadId, TurnItemId, type Handoff } from "@goat2/contracts";
import { PHONE_HANDOFF_PATH } from "../components/chat/HandoffCard.tsx";
import type { MachineRef } from "@goat2/contracts-rs";
import { readSecretRequestExtras, type SecretRequestExtras } from "@goat2/client/secret-request-extras";
import { secretRequestOrigin } from "@goat2/client/secret-request-presentation";
import type { SecretRequestHostFacts, SecretRequestTurnItem } from "../components/chat/SecretRequestCard.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2DockHandoffEntry, Goat2DockSecretEntry } from "./requests.ts";

export function safeDateTime(value: string | null | undefined): DateTime.Utc {
  if (typeof value === "string" && value.trim().length > 0) {
    try {
      return DateTime.makeUnsafe(value);
    } catch {
      // Fall through to epoch sentinel for unparseable timestamps.
    }
  }
  return DateTime.makeUnsafe("1970-01-01T00:00:00.000Z");
}

export function toDockSecretItem(
  threadId: string,
  entry: Goat2DockSecretEntry,
  fallbackLabel: string,
): SecretRequestTurnItem {
  const { request, secret } = entry;
  const at = safeDateTime(request.at);
  const { origin } = secretRequestOrigin(secret);
  const requestKind =
    secret.kind === "login" ? "login" : secret.kind === "card" ? "card" : undefined;
  return {
    id: TurnItemId.make(request.requestId),
    threadId: ThreadId.make(threadId),
    runId: request.runId ? RunId.make(request.runId) : null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "pending",
    title: null,
    startedAt: at,
    completedAt: null,
    updatedAt: at,
    type: "secret_request",
    label: secret.label.trim() || request.summary.trim() || fallbackLabel,
    reason: secret.reason,
    secretStatus: "pending",
    ...(secret.placeholder !== undefined ? { placeholder: secret.placeholder } : {}),
    ...(secret.delivery === "file" ? { delivery: "file" as const } : {}),
    ...(origin !== undefined ? { siteOrigin: origin } : {}),
    ...(requestKind !== undefined ? { requestKind } : {}),
  };
}

// A page picture can be large, so each request is read once and not on every render.
const extrasByRequest = new WeakMap<object, SecretRequestExtras>();

/** The rest of the request, which the turn item has no place for. */
export function toSecretHostFacts(
  entry: Goat2DockSecretEntry,
  machine: MachineRef | undefined,
): SecretRequestHostFacts {
  let extras = extrasByRequest.get(entry.secret);
  if (!extras) {
    extras = readSecretRequestExtras(entry.secret);
    extrasByRequest.set(entry.secret, extras);
  }
  return {
    kind: entry.secret.kind,
    extras,
    originConflict: secretRequestOrigin(entry.secret).conflict,
    machine,
  };
}

export interface McpSignInTarget {
  readonly server: string;
  readonly accountId?: string | undefined;
  readonly moreAccess?: boolean | undefined;
}

/** The sign-in a handoff asks for, when it is one of an external MCP server. */
export function mcpSignInTarget(entry: Goat2DockHandoffEntry | null): McpSignInTarget | null {
  const target = entry?.handoff.target;
  // A kind of a newer host has free fields, so the name of the kind alone does not type the rest.
  if (target?.kind !== "mcp_sign_in" || !("server" in target) || typeof target.server !== "string") return null;
  return target as McpSignInTarget;
}

export function toDockHandoff(
  threadId: string,
  entry: Goat2DockHandoffEntry,
  fallbackTitle: string,
): Handoff {
  const { request, handoff } = entry;
  const isDesktop = handoff.target.kind === "desktop";
  const isPhone = handoff.target.kind === "phone";
  const path = isDesktop ? "computer_use.grant" : isPhone ? PHONE_HANDOFF_PATH : "handoff.browser";
  const title = handoff.title.trim() || request.summary.trim() || fallbackTitle;
  const summary = request.summary.trim();
  const reason = request.context?.trim() || (summary && summary !== title ? summary : "");
  let expiresAt: DateTime.Utc | null = null;
  if (request.expiresAt) {
    try {
      expiresAt = DateTime.makeUnsafe(request.expiresAt);
    } catch {
      expiresAt = null;
    }
  }
  return {
    handoffId: TurnItemId.make(request.requestId),
    kind: isDesktop ? "approval" : isPhone ? "mfa" : "oauth",
    title,
    reason,
    requestedBy: {
      threadId: ThreadId.make(threadId),
      providerInstanceId: ProviderInstanceId.make("goat"),
      path,
    },
    target: {
      environmentId: GOAT2_ENVIRONMENT_ID,
      path,
    },
    dedupeKey: request.requestId,
    state: "pending",
    expiresAt,
    createdAt: safeDateTime(request.at),
    actor: { type: "server" },
  };
}

export function extractSafeHttpsUrl(text: string): string | null {
  const match = /https:\/\/[^\s<>()]+/u.exec(text);
  if (!match) return null;
  const candidate = match[0].replace(/[.,;:!?]+$/u, "");
  try {
    const parsed = new URL(candidate);
    return parsed.protocol === "https:" ? parsed.toString() : null;
  } catch {
    return null;
  }
}
