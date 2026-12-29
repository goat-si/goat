// External store for the live part of Settings > Agent approvals: the task leases in force and the receipts of recent
// control runs on this machine (/api/control/approvals, crates/goat2-host-ws/src/agent_approvals_http.rs).
//
// No useEffect: the first subscriber starts the reads, and the last one ends them. While the page is open and visible it
// reads again every few seconds, because an agent can open a lease or finish a run at any time.
import type { ControlApprovalsSnapshot } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { makeVisibilityAwareTickStore } from "../lib/clock.ts";
import { buildHeaders, resolveEndpoint } from "../settings/connectors/connectorsStore.ts";

const PATH = "/api/control/approvals";
const REREAD_MS = 10_000;

export interface ControlApprovalsState {
  /** "unavailable": this host or this connection has no such list. It is no proof that there are no approvals. */
  readonly status: "loading" | "ready" | "error" | "unavailable";
  /** Its lease ends are by this device's clock. */
  readonly data: ControlApprovalsSnapshot | null;
}

const LOADING: ControlApprovalsState = { status: "loading", data: null };
const OTHER_MACHINE: ControlApprovalsState = { status: "unavailable", data: null };

const rereadTick = makeVisibilityAwareTickStore(() => Math.floor(Date.now() / REREAD_MS), REREAD_MS);
const listeners = new Set<() => void>();
let state = LOADING;
let reading: AbortController | null = null;
let stop: (() => void) | null = null;

function set(next: ControlApprovalsState) {
  state = next;
  for (const listener of listeners) listener();
}

/** Moves the ends of the leases from the host's clock to this one. */
function onThisClock(snapshot: ControlApprovalsSnapshot): ControlApprovalsSnapshot {
  const ahead = Date.now() - snapshot.serverNowMs;
  return {
    ...snapshot,
    leases: snapshot.leases.map((lease) => ({ ...lease, expiresAtMs: lease.expiresAtMs + ahead })),
  };
}

/** Reads the list again. An older read that is still on its way is dropped, so it never replaces a newer answer. */
export async function refreshControlApprovals(): Promise<void> {
  reading?.abort();
  const mine = new AbortController();
  reading = mine;
  // What was read before stays on the page while the host does not answer.
  const failed = () => { if (reading === mine) set({ status: "error", data: state.data }); };
  const endpoint = resolveEndpoint();
  if (!endpoint) return failed();
  try {
    const response = await endpoint.fetchFn(endpoint.base + PATH, {
      headers: buildHeaders(endpoint.token, false),
      cache: "no-store",
      signal: mine.signal,
    });
    if (response.status === 404) {
      if (reading === mine) set(OTHER_MACHINE);
      return;
    }
    const body = (await response.json()) as ControlApprovalsSnapshot;
    if (!response.ok || !Array.isArray(body.leases) || !Array.isArray(body.receipts)) return failed();
    if (reading === mine) set({ status: "ready", data: onThisClock(body) });
  } catch {
    failed();
  }
}

/** Throws unless the host confirmed the change. The list is read again either way: a part of it may have happened. */
async function change(action: "revoke" | "undo", payload: Readonly<Record<string, string>>): Promise<void> {
  try {
    const endpoint = resolveEndpoint();
    if (!endpoint) throw new Error("host_offline");
    const response = await endpoint.fetchFn(endpoint.base + PATH + "/" + action, {
      method: "POST",
      headers: buildHeaders(endpoint.token, true),
      cache: "no-store",
      body: JSON.stringify(payload),
    });
    if (!response.ok) throw new Error("http_" + response.status);
  } finally {
    await refreshControlApprovals();
  }
}

export const revokeControlLease = (leaseId: string) => change("revoke", { leaseId });
export const undoControlRun = (receiptId: string) => change("undo", { receiptId });

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (stop === null) {
    const read = () => void refreshControlApprovals();
    const ends = [rereadTick.subscribe(read), subscribeDesktopHostEndpoint(read)];
    stop = () => { for (const end of ends) end(); };
    read();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    stop?.();
    stop = null;
    reading?.abort();
    reading = null;
    state = LOADING;
  };
}

const never = () => () => undefined;
const current = () => state;
const other = () => OTHER_MACHINE;

/** The leases and receipts of this machine. Another machine shows its own: see the route's own reason. */
export function useControlApprovals(thisMachine: boolean): ControlApprovalsState {
  return useSyncExternalStore(thisMachine ? subscribe : never, thisMachine ? current : other, thisMachine ? current : other);
}
