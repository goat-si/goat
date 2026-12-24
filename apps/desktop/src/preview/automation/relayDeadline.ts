// Monotonic relay deadline clock and in-flight cancel notifications shared by ScreenRelay,
// AutomationPort, and AgentTabHost (split from ./AutomationPort.ts to keep it under the line cap).

/**
 * The one clock every relay deadline on the desktop is measured on (P3-S): monotonic, so a wall-clock step cannot
 * extend a deadline. The relay adapter, the port, TabLife and the busy-page probe all read it; a deadlineAt is on this
 * clock in this process only (the renderer gets a separate stamp, see Manager.ts).
 */
export const deadlineClock = (): number => performance.now();

/**
 * Relay request ids the host cancelled while this desktop served them (screen_tab_cancel, GOAT 1 #1303): the cell
 * behind the request stopped waiting, so nothing more of it may reach the page. ScreenRelay adds an id when the
 * cancel arrives and removes it when the request settles, so the set holds only requests still being served.
 */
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

/** Whether a relay request may no longer act: its deadlineAt (on deadlineClock) passed, or the host cancelled it. */
export const relayDeadlinePassed = (requestId: string, deadlineAt: number | undefined): boolean =>
  cancelledRelayRequests.has(requestId) || (deadlineAt !== undefined && deadlineClock() >= deadlineAt);
