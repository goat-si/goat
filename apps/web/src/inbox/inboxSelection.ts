// Tracks the machine-qualified thread key currently displayed in Inbox detail so the notification
// coordinator suppresses redundant banners and sounds for the exact item the person is reading.
let selectedInboxThreadId: string | null = null;

export function activeInboxThreadId(): string | null {
  return selectedInboxThreadId;
}

export function setActiveInboxThreadId(threadId: string | null): void {
  selectedInboxThreadId = threadId;
}
