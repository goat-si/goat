// External store polling Desktop's LocalUiOnly `/api/account/phone-admits` endpoint
// so online Desktop members surface 1-click Approve / Deny cards with 6-digit SAS codes
// when a mobile phone signs into the same GOAT account (T6). Zero useEffect hooks.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { resolveHostHttpConfig } from "../fleet/fleetControlClient.ts";
import {
  answerPhoneAccountAdmit,
  fetchPhoneAccountAdmits,
  type PhoneAccountAdmitRequest,
} from "../auth/cloudAccountApi.ts";

const EMPTY: ReadonlyArray<PhoneAccountAdmitRequest> = [];
const POLL_INTERVAL_MS = 3000;

let requests: ReadonlyArray<PhoneAccountAdmitRequest> = EMPTY;
const listeners = new Set<() => void>();
let stopPolling: (() => void) | null = null;
let inFlight = false;

function emit(next: ReadonlyArray<PhoneAccountAdmitRequest>): void {
  if (JSON.stringify(next) === JSON.stringify(requests)) return;
  requests = next.length === 0 ? EMPTY : next;
  for (const l of listeners) l();
}

async function pollOnce(): Promise<void> {
  if (inFlight || listeners.size === 0) return;
  const config = resolveHostHttpConfig();
  if (!config) return;
  inFlight = true;
  try {
    const next = await fetchPhoneAccountAdmits(config);
    emit(next);
  } catch {
    // Ignore transient local host / Pen restarts cleanly.
  } finally {
    inFlight = false;
  }
}

export const phoneAccountAdmitsStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    if (listeners.size === 1 && stopPolling === null && resolveHostHttpConfig() !== null) {
      const poll = () => void pollOnce();
      if (typeof document === "undefined" || document.visibilityState !== "hidden") poll();
      stopPolling = visibleInterval(poll, POLL_INTERVAL_MS);
    }
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0) {
        stopPolling?.();
        stopPolling = null;
      }
    };
  },
  getSnapshot(): ReadonlyArray<PhoneAccountAdmitRequest> {
    return requests;
  },
  async answer(id: string, accept: boolean): Promise<{ readonly ok: true; readonly state: string } | { readonly ok: false; readonly message: string }> {
    const config = resolveHostHttpConfig();
    if (!config) return { ok: false, message: "Local host unavailable." };
    const result = await answerPhoneAccountAdmit(config, id, accept);
    if (result.ok) {
      emit(requests.filter((r) => r.id !== id));
    }
    return result;
  },
};
