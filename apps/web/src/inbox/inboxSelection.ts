// Tracks the machine-qualified thread key currently displayed in Inbox detail so the notification
// coordinator and client presence controller react cleanly without extra React hooks.
let selectedInboxThreadId: string | null = null;
const listeners = new Set<() => void>();

export function activeInboxThreadId(): string | null {
  return selectedInboxThreadId;
}

export function setActiveInboxThreadId(threadId: string | null): void {
  if (selectedInboxThreadId === threadId) return;
  selectedInboxThreadId = threadId;
  for (const listener of listeners) listener();
}

export function subscribeActiveInboxThread(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
