// P15: each desktop thread popout's host client keeps its own outbox. Two clients saving one stored list overwrite
// each other's messages, so a popout never touches the main window's list ("goat2.outbox.v1"). When a popout closes
// (the desktop app says so), or at the next start for one that closed while this page was away, the main window takes
// over what it still had: queued, unconfirmed or failed messages show here with their own ids (the host dedupes).
import type { DesktopThreadPopoutRef, DesktopThreadPopoutsBridge } from "../env.d.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import { ownerStores, priorOwnerStores } from "../host/secureSnapshot.ts";
import { threadKey } from "../host/threadIdentity.ts";

export const THREAD_POPOUT_OUTBOX_PREFIX = "goat2.outbox.v1:popout:";

/** The stored outbox of the popout showing this thread. */
function outboxPrefix(scope?: string | null) {
  return scope ? `goat2.outbox.v2.${scope}:popout:` : THREAD_POPOUT_OUTBOX_PREFIX;
}

export function threadPopoutOutboxKey(ref: DesktopThreadPopoutRef, scope?: string | null): string {
  return outboxPrefix(scope) + threadKey(ref.threadId, ref.machineId === null ? null : { nodeId: ref.machineId });
}

const STATUSES: ReadonlySet<string> = new Set(["queued", "sending", "confirmed", "unconfirmed", "failed"]);
const isEntry = (value: unknown): value is OutboxEntry => {
  if (typeof value !== "object" || value === null) return false;
  const e = value as Record<string, unknown>;
  return typeof e["clientRequestId"] === "string" && typeof e["text"] === "string" && typeof e["target"] === "object" &&
    e["target"] !== null && Array.isArray(e["reqIds"]) && typeof e["status"] === "string" && STATUSES.has(e["status"]);
};

type AdoptingClient = { readonly storageScope?: string | null; adoptOutboxEntries(entries: ReadonlyArray<OutboxEntry>): number };

/** Moves a closed popout's kept messages into this client's outbox and drops its stored list. */
export function adoptThreadPopoutOutbox(client: AdoptingClient, storageKey: string, storage: Storage = localStorage, sealed = ownerStores.get(client)): number {
  let parsed: unknown;
  try {
    const raw = (sealed ?? storage).getItem(storageKey);
    if (raw === null) return 0;
    parsed = JSON.parse(raw);
  } catch {
    return 0;
  }
  // Queued messages go out at once, as the main window's own would (HostClient.adoptOutboxEntries flushes).
  const joined = Array.isArray(parsed) ? client.adoptOutboxEntries(parsed.filter(isEntry)) : 0;
  try {
    storage.removeItem(storageKey);
  } catch {
    // A blocked store keeps the list; the next start tries again.
  }
  return joined;
}

/** The main window takes over each popout's outbox when it closes, and at start the ones no open popout owns. */
export function startThreadPopoutOutboxAdoption(
  client: AdoptingClient,
  popouts: DesktopThreadPopoutsBridge | undefined,
  storage: Storage = localStorage,
): () => void {
  if (popouts === undefined) return () => {};
  // Window discovery works before login. Only a bound client may adopt kept sends.
  const canAdopt = client.storageScope === undefined || ownerStores.has(client);
  // After a host restart a popout that closed before its own account answer leaves its list under the last run's scope.
  const prior = priorOwnerStores.get(client);
  const runs = [{ storageScope: client.storageScope, store: ownerStores.get(client) }, ...(prior ? [prior] : [])];
  let stopped = false;
  void popouts.list().then(
    (open) => {
      if (stopped || !canAdopt) return;
      for (const run of runs) {
        const owned = new Set(open.map((ref) => threadPopoutOutboxKey(ref, run.storageScope)));
        const orphans: string[] = [];
        for (let i = 0; i < storage.length; i += 1) {
          const key = storage.key(i);
          if (key !== null && key.startsWith(outboxPrefix(run.storageScope)) && !owned.has(key)) orphans.push(key);
        }
        for (const key of orphans) adoptThreadPopoutOutbox(client, key, storage, run.store);
      }
    },
    () => undefined,
  );
  const stopClosed = popouts.onClosed?.((ref) => {
    if (stopped || !canAdopt) return;
    for (const run of runs) adoptThreadPopoutOutbox(client, threadPopoutOutboxKey(ref, run.storageScope), storage, run.store);
  });
  return () => {
    stopped = true;
    stopClosed?.();
  };
}
