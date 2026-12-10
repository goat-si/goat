/**
 * Tracks GOAT 2 `input.accepted` `clientRequestId` values (which correspond to mobile outbox
 * `commandId` values) on projected thread snapshots so uncertain-delivery checks can match an
 * exact host-accepted idempotency key without fragile text/timestamp heuristics.
 */
import { createThreadConfirmationTracker } from "../outbox.ts";

/** The app's one tracker; tests reset it with clearForTests(). */
export const goat2ThreadConfirmations = createThreadConfirmationTracker();

export function recordGoat2ProjectionFollowUpMode(
  projection: object,
  mode: string,
  environmentId?: string,
  threadId?: string,
): void {
  goat2ThreadConfirmations.recordFollowUpMode(projection, mode, environmentId, threadId);
}

export function getGoat2ProjectionFollowUpMode(
  projection: object | null | undefined,
  environmentId?: string,
  threadId?: string,
): string | undefined {
  return goat2ThreadConfirmations.getFollowUpMode(projection, environmentId, threadId);
}

export function recordGoat2ProjectionClientRequestIds(
  projection: object,
  messages: object | null | undefined,
  ids: ReadonlySet<string>,
  scope?: { readonly environmentId?: string | undefined; readonly threadId: string },
): void {
  goat2ThreadConfirmations.recordClientRequestIds(projection, messages, ids, scope);
}

export function hasGoat2ConfirmedClientRequestId(input: {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projection?: { readonly messages?: object } | null;
  readonly clientRequestId: string;
}): boolean {
  return goat2ThreadConfirmations.hasConfirmedClientRequestId(input);
}
