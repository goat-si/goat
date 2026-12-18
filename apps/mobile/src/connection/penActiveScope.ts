/**
 * The thread a person is looking at, for the native frame batcher behind the Rust Pen transport
 * (penTransportBridge.ts). A focused thread screen claims it and releases it on blur or unmount.
 * Claims stack: the newest live claim wins, and releasing one hands the scope back to the claim
 * below it, so two screens that overlap during a navigation never clear each other.
 *
 * No imports: screens read this without pulling the transport into their module graph.
 */
export interface PenActiveScope {
  readonly environmentId: string;
  readonly threadId: string;
}

type PenActiveScopeListener = (scope: PenActiveScope | null) => void;

const claims: Array<{ readonly token: symbol; readonly scope: PenActiveScope }> = [];
const listeners = new Set<PenActiveScopeListener>();

function publish(): void {
  const scope = currentPenActiveScope();
  for (const listener of [...listeners]) listener(scope);
}

export function currentPenActiveScope(): PenActiveScope | null {
  return claims.at(-1)?.scope ?? null;
}

/** Makes scope the active one until the returned release runs; release is idempotent. */
export function claimPenActiveScope(scope: PenActiveScope): () => void {
  const token = Symbol("pen-active-scope");
  claims.push({ token, scope: { environmentId: scope.environmentId, threadId: scope.threadId } });
  publish();
  return () => {
    const index = claims.findIndex((claim) => claim.token === token);
    if (index === -1) return;
    const wasCurrent = index === claims.length - 1;
    claims.splice(index, 1);
    if (wasCurrent) publish();
  };
}

export function subscribePenActiveScope(listener: PenActiveScopeListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function resetPenActiveScopeForTests(): void {
  claims.length = 0;
  listeners.clear();
}
