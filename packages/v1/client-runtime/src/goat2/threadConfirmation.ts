/**
 * Tracks GOAT 2 `input.accepted` `clientRequestId` values (which correspond to mobile outbox
 * `commandId` values) on projected thread snapshots so uncertain-delivery checks can match an
 * exact host-accepted idempotency key without fragile text/timestamp heuristics.
 */

const MAX_TRACKED_THREADS = 128;
const MAX_IDS_PER_THREAD = 512;

const projectionClientRequestIds = new WeakMap<object, ReadonlySet<string>>();
const projectionFollowUpModes = new WeakMap<object, string>();
const threadFollowUpModes = new Map<string, string>();

export function recordGoat2ProjectionFollowUpMode(projection: object, mode: string, environmentId?: string, threadId?: string): void {
  projectionFollowUpModes.set(projection, mode);
  if (environmentId && threadId) {
    const key = threadScopeKey(environmentId, threadId);
    threadFollowUpModes.delete(key);
    threadFollowUpModes.set(key, mode);
    if (threadFollowUpModes.size > MAX_TRACKED_THREADS) threadFollowUpModes.delete(threadFollowUpModes.keys().next().value!);
  }
}

export function getGoat2ProjectionFollowUpMode(projection: object | null | undefined, environmentId?: string, threadId?: string): string | undefined {
  return (projection == null ? undefined : projectionFollowUpModes.get(projection)) ??
    (environmentId && threadId ? threadFollowUpModes.get(threadScopeKey(environmentId, threadId)) : undefined);
}
const threadClientRequestIds = new Map<string, Set<string>>();

function threadScopeKey(environmentId: string, threadId: string): string {
  return `${environmentId}\u0000${threadId}`;
}

export function recordGoat2ProjectionClientRequestIds(
  projection: object,
  messages: object | null | undefined,
  ids: ReadonlySet<string>,
  scope?: { readonly environmentId?: string | undefined; readonly threadId: string },
): void {
  projectionClientRequestIds.set(projection, ids);
  if (messages !== null && messages !== undefined) {
    projectionClientRequestIds.set(messages, ids);
  }
  if (scope === undefined || scope.environmentId === undefined || scope.environmentId.length === 0 || ids.size === 0) {
    return;
  }
  const key = threadScopeKey(scope.environmentId, scope.threadId);
  let bucket = threadClientRequestIds.get(key);
  if (bucket !== undefined) {
    // Refresh thread recency.
    threadClientRequestIds.delete(key);
    threadClientRequestIds.set(key, bucket);
  } else {
    bucket = new Set<string>();
    threadClientRequestIds.set(key, bucket);
    while (threadClientRequestIds.size > MAX_TRACKED_THREADS) {
      const oldest = threadClientRequestIds.keys().next().value;
      if (oldest === undefined) break;
      threadClientRequestIds.delete(oldest);
    }
  }
  for (const id of ids) {
    if (id.length === 0) continue;
    if (bucket.has(id)) {
      bucket.delete(id);
    }
    bucket.add(id);
    while (bucket.size > MAX_IDS_PER_THREAD) {
      const oldestId = bucket.values().next().value;
      if (oldestId === undefined) break;
      bucket.delete(oldestId);
    }
  }
}

export function hasGoat2ConfirmedClientRequestId(input: {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projection?: { readonly messages?: object } | null;
  readonly clientRequestId: string;
}): boolean {
  const { clientRequestId } = input;
  if (clientRequestId.length === 0) return false;
  if (input.projection !== null && input.projection !== undefined) {
    if (projectionClientRequestIds.get(input.projection)?.has(clientRequestId) === true) {
      return true;
    }
    if (
      input.projection.messages !== undefined &&
      projectionClientRequestIds.get(input.projection.messages)?.has(clientRequestId) === true
    ) {
      return true;
    }
  }
  const key = threadScopeKey(input.environmentId, input.threadId);
  return threadClientRequestIds.get(key)?.has(clientRequestId) === true;
}

export function clearGoat2ConfirmedClientRequestIdsForTests(): void {
  threadClientRequestIds.clear();
}
