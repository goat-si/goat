// Use a monotonic deadline local to this process. The renderer gets its own timestamp.
export const deadlineClock = (): number => performance.now();

// Stop dispatching as soon as the host cancels. ScreenRelay removes the ID when the request settles.
const cancelledRelayRequests = new Set<string>();
const cancelledRelayListeners = new Map<string, Set<() => void>>();

export const cancelRelayRequest = (requestId: string): void => {
  cancelledRelayRequests.add(requestId);
  const listeners = cancelledRelayListeners.get(requestId);
  if (listeners) {
    cancelledRelayListeners.delete(requestId);
    for (const listener of [...listeners]) listener();
  }
};

export const settleRelayRequest = (requestId: string): void => {
  cancelledRelayRequests.delete(requestId);
  cancelledRelayListeners.delete(requestId);
};

export const onRelayRequestCancelled = (requestId: string, listener: () => void): (() => void) => {
  if (cancelledRelayRequests.has(requestId)) {
    listener();
    return () => undefined;
  }
  let listeners = cancelledRelayListeners.get(requestId);
  if (!listeners) {
    listeners = new Set();
    cancelledRelayListeners.set(requestId, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = cancelledRelayListeners.get(requestId);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) cancelledRelayListeners.delete(requestId);
  };
};

/** Which attachment a relay request id belongs to and its number there ("<epoch>.<attachment>:<n>"); null for another shape. */
export const relayRequestSeq = (requestId: string): { readonly client: string; readonly seq: number } | null => {
  const [, client, seq] = /^[0-9a-f]{32}\.([^:\s]{1,95}):(\d{1,15})$/.exec(requestId) ?? [];
  return client !== undefined && seq !== undefined ? { client, seq: Number(seq) } : null;
};

export const relayDeadlinePassed = (requestId: string, deadlineAt: number | undefined): boolean =>
  cancelledRelayRequests.has(requestId) || (deadlineAt !== undefined && deadlineClock() >= deadlineAt);
