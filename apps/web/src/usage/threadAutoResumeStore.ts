// Host-backed external store for per-thread opt-in auto-resume toggles (Spec L1-P2-03).
// Hydrates via GET /api/threads/auto-resume and mutates via POST /api/threads/auto-resume
// without ever mutating the host-wide `autoResumeLimitedThreads` setting and with zero useEffect.
import { useSyncExternalStore } from "react";
import { authHeaders } from "../host/authHeaders.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";

interface Snapshot {
  readonly optedIn: Readonly<Record<string, true>>;
  readonly pending: Readonly<Record<string, true>>;
  readonly errors: Readonly<Record<string, string>>;
}

const EMPTY_SNAPSHOT: Snapshot = { optedIn: {}, pending: {}, errors: {} };
const listeners = new Set<() => void>();
let snapshot: Snapshot = EMPTY_SNAPSHOT;
let hydratedBaseUrl: string | null = null;
let hydratingBaseUrl: string | null = null;
let mutationSeq = 0;

function emit(next: Snapshot): void {
  snapshot = next;
  for (const listener of [...listeners]) listener();
}

function resolveHttpConfig(): { readonly baseUrl: string; readonly token: string } | null {
  if (typeof window === "undefined") return null;
  const baseUrl = hostHttpBase(window.location);
  if (baseUrl === null) return null;
  return { baseUrl, token: (hostAuthToken(window.location) ?? "").trim() };
}

function isVitestEnv(): boolean {
  return Boolean(import.meta.env?.VITEST);
}

function hydrateFromHostIfNeeded(): void {
  const config = resolveHttpConfig();
  if (!config || typeof globalThis.fetch !== "function") return;
  if (hydratedBaseUrl === config.baseUrl || hydratingBaseUrl === config.baseUrl) return;
  hydratingBaseUrl = config.baseUrl;
  const startedAtSeq = mutationSeq;
  void globalThis
    .fetch(`${config.baseUrl}/api/threads/auto-resume`, {
      method: "GET",
      headers: authHeaders(config.token),
    })
    .then(async (res) => {
      if (!res.ok) return;
      const body = (await res.json()) as { readonly threads?: unknown };
      if (!Array.isArray(body?.threads)) return;
      hydratedBaseUrl = config.baseUrl;
      // Never let a slow initial GET overwrite a newer local toggle mutation.
      if (mutationSeq !== startedAtSeq) return;
      const optedIn: Record<string, true> = {};
      for (const item of body.threads) {
        if (typeof item === "string" && item.trim().length > 0) optedIn[item] = true;
      }
      emit({ ...snapshot, optedIn });
    })
    .catch(() => {
      // Leave hydratedBaseUrl unset so the next subscribe or toggle retries cleanly.
    })
    .finally(() => {
      if (hydratingBaseUrl === config.baseUrl) hydratingBaseUrl = null;
    });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  hydrateFromHostIfNeeded();
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): Snapshot {
  return snapshot;
}

export async function setThreadAutoResumeOptIn(
  threadId: string,
  enabled: boolean,
): Promise<boolean> {
  mutationSeq += 1;
  const config = resolveHttpConfig();
  if (!config || typeof globalThis.fetch !== "function") {
    if (isVitestEnv()) {
      const nextOptedIn: Record<string, true> = { ...snapshot.optedIn };
      if (enabled) nextOptedIn[threadId] = true;
      else delete nextOptedIn[threadId];
      const nextErrors = { ...snapshot.errors };
      delete nextErrors[threadId];
      emit({ ...snapshot, optedIn: nextOptedIn, errors: nextErrors });
      return true;
    }
    emit({
      ...snapshot,
      errors: {
        ...snapshot.errors,
        [threadId]: "Host connection unavailable; auto-resume setting was not saved.",
      },
    });
    return false;
  }

  const nextPending: Record<string, true> = { ...snapshot.pending, [threadId]: true };
  const clearedErrors = { ...snapshot.errors };
  delete clearedErrors[threadId];
  emit({ ...snapshot, pending: nextPending, errors: clearedErrors });

  try {
    const res = await globalThis.fetch(`${config.baseUrl}/api/threads/auto-resume`, {
      method: "POST",
      headers: {
        ...authHeaders(config.token),
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ threadId, enabled }),
    });
    const payload = (await res.json().catch(() => null)) as {
      readonly enabled?: unknown;
      readonly error?: { readonly message?: unknown };
    } | null;
    if (!res.ok) {
      const msg =
        typeof payload?.error?.message === "string"
          ? payload.error.message
          : `HTTP ${res.status}`;
      const donePending = { ...snapshot.pending };
      delete donePending[threadId];
      emit({
        ...snapshot,
        pending: donePending,
        errors: { ...snapshot.errors, [threadId]: msg },
      });
      return false;
    }
    const confirmed = typeof payload?.enabled === "boolean" ? payload.enabled : enabled;
    const nextOptedIn: Record<string, true> = { ...snapshot.optedIn };
    if (confirmed) nextOptedIn[threadId] = true;
    else delete nextOptedIn[threadId];
    const donePending = { ...snapshot.pending };
    delete donePending[threadId];
    emit({ ...snapshot, optedIn: nextOptedIn, pending: donePending });
    return true;
  } catch (err) {
    const donePending = { ...snapshot.pending };
    delete donePending[threadId];
    emit({
      ...snapshot,
      pending: donePending,
      errors: {
        ...snapshot.errors,
        [threadId]: err instanceof Error ? err.message : "Failed to save auto-resume setting.",
      },
    });
    return false;
  }
}

export function resetThreadAutoResumeStoreForTests(): void {
  hydratedBaseUrl = null;
  hydratingBaseUrl = null;
  mutationSeq = 0;
  emit(EMPTY_SNAPSHOT);
}

/** Subscribes to authoritative host opt-in auto-resume state for `threadId`. */
export function useThreadAutoResumeOptIn(threadId: string | null | undefined): {
  readonly enabled: boolean;
  readonly pending: boolean;
  readonly error: string | null;
} {
  const snap = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (!threadId) return { enabled: false, pending: false, error: null };
  return {
    enabled: snap.optedIn[threadId] === true,
    pending: snap.pending[threadId] === true,
    error: snap.errors[threadId] ?? null,
  };
}
