/**
 * Tracks GOAT 2 `input.accepted` `clientRequestId` values (which correspond to mobile outbox
 * `commandId` values) on projected thread snapshots so uncertain-delivery checks can match an
 * exact host-accepted idempotency key without fragile text/timestamp heuristics.
 */
import { createThreadConfirmationTracker } from "@goat2/client";

const defaultTracker = createThreadConfirmationTracker();

export function recordGoat2ProjectionFollowUpMode(
  projection: object,
  mode: string,
  environmentId?: string,
  threadId?: string,
): void {
  defaultTracker.recordFollowUpMode(projection, mode, environmentId, threadId);
}

export function getGoat2ProjectionFollowUpMode(
  projection: object | null | undefined,
  environmentId?: string,
  threadId?: string,
): string | undefined {
  return defaultTracker.getFollowUpMode(projection, environmentId, threadId);
}

export function recordGoat2ProjectionClientRequestIds(
  projection: object,
  messages: object | null | undefined,
  ids: ReadonlySet<string>,
  scope?: { readonly environmentId?: string | undefined; readonly threadId: string },
): void {
  defaultTracker.recordClientRequestIds(projection, messages, ids, scope);
}

export function hasGoat2ConfirmedClientRequestId(input: {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projection?: { readonly messages?: object } | null;
  readonly clientRequestId: string;
}): boolean {
  return defaultTracker.hasConfirmedClientRequestId(input);
}

export function clearGoat2ConfirmedClientRequestIdsForTests(): void {
  defaultTracker.clearForTests();
}
