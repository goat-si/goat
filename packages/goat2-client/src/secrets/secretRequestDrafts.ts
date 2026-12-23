/**
 * Keeps what the person typed into a secret request card while they look at another thread.
 *
 * Memory only. The two minutes start when the card leaves the screen, and any answer clears the draft.
 */

// This package has no DOM types. Every client that runs it has timers.
declare const setTimeout: (run: () => void, delayMs: number) => unknown;
declare const clearTimeout: (timer: unknown) => void;

export const SECRET_REQUEST_DRAFT_TTL_MS = 2 * 60 * 1000;

export interface SecretRequestDraft {
  readonly secret: string;
  readonly username: string;
  readonly setupKey: string;
}

export const EMPTY_SECRET_REQUEST_DRAFT: SecretRequestDraft = Object.freeze({
  secret: "",
  username: "",
  setupKey: "",
});

export interface SecretRequestDraftStore {
  readonly read: (requestKey: string) => SecretRequestDraft;
  readonly write: (requestKey: string, draft: SecretRequestDraft) => void;
  /** Call when the card appears: a visible draft does not expire. */
  readonly hold: (requestKey: string) => void;
  /** Call when the card leaves the screen: starts the two minutes. */
  readonly release: (requestKey: string) => void;
  /** Call on submit, decline and cancel. */
  readonly clear: (requestKey: string) => void;
  readonly subscribe: (listener: () => void) => () => void;
}

interface Entry {
  readonly draft: SecretRequestDraft;
  readonly expiresAt: number | null;
  readonly cancelTimer: (() => void) | null;
}

function isEmpty(draft: SecretRequestDraft): boolean {
  return draft.secret === "" && draft.username === "" && draft.setupKey === "";
}

export function createSecretRequestDraftStore(options?: {
  readonly now?: () => number;
  /** Runs the callback after the delay and returns a cancel function. */
  readonly schedule?: (run: () => void, delayMs: number) => () => void;
}): SecretRequestDraftStore {
  const now = options?.now ?? (() => Date.now());
  const schedule =
    options?.schedule ??
    ((run: () => void, delayMs: number) => {
      const timer = setTimeout(run, delayMs);
      return () => clearTimeout(timer);
    });
  const entries = new Map<string, Entry>();
  // The dock and the timeline can show one request at the same time. The two minutes start when the last card leaves.
  const holders = new Map<string, number>();
  const listeners = new Set<() => void>();
  const emit = () => {
    for (const listener of listeners) listener();
  };
  const clear = (requestKey: string) => {
    const entry = entries.get(requestKey);
    if (!entry) return;
    entry.cancelTimer?.();
    entries.delete(requestKey);
    emit();
  };
  const expiring = (requestKey: string, draft: SecretRequestDraft): Entry => ({
    draft,
    expiresAt: now() + SECRET_REQUEST_DRAFT_TTL_MS,
    cancelTimer: schedule(() => clear(requestKey), SECRET_REQUEST_DRAFT_TTL_MS),
  });

  return {
    clear,
    read: (requestKey) => {
      const entry = entries.get(requestKey);
      if (!entry) return EMPTY_SECRET_REQUEST_DRAFT;
      // A sleeping laptop can delay the timer, so the deadline is checked here too.
      if (entry.expiresAt !== null && now() >= entry.expiresAt) {
        entry.cancelTimer?.();
        entries.delete(requestKey);
        return EMPTY_SECRET_REQUEST_DRAFT;
      }
      return entry.draft;
    },
    write: (requestKey, draft) => {
      if (isEmpty(draft)) {
        clear(requestKey);
        return;
      }
      entries.get(requestKey)?.cancelTimer?.();
      const held = holders.has(requestKey);
      entries.set(requestKey, held ? { draft, expiresAt: null, cancelTimer: null } : expiring(requestKey, draft));
      emit();
    },
    hold: (requestKey) => {
      holders.set(requestKey, (holders.get(requestKey) ?? 0) + 1);
      const entry = entries.get(requestKey);
      if (!entry) return;
      if (entry.expiresAt !== null && now() >= entry.expiresAt) {
        clear(requestKey);
        return;
      }
      entry.cancelTimer?.();
      entries.set(requestKey, { draft: entry.draft, expiresAt: null, cancelTimer: null });
    },
    release: (requestKey) => {
      const left = (holders.get(requestKey) ?? 1) - 1;
      if (left > 0) {
        holders.set(requestKey, left);
        return;
      }
      holders.delete(requestKey);
      const entry = entries.get(requestKey);
      if (!entry) return;
      entry.cancelTimer?.();
      entries.set(requestKey, expiring(requestKey, entry.draft));
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
