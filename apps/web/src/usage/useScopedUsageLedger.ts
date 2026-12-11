// The CLI token and cost ledger of another machine, or of the whole fleet merged (query_usage with machine or fleet,
// host status remoteUsageLedger). Read once per target while Tokens & cost shows it and again on Refresh; nothing
// polls. The connected host's own ledger keeps its live feed (subscribe_usage) and never goes through here.
import { useEffect, useRef, useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ScopedUsageLedger } from "@goat2/client";

export type UsageLedgerTarget = { readonly machine: MachineRef } | { readonly fleet: true };

/** local: the connected host's own feed applies; unsupported: the host cannot read other machines' ledgers. */
export type ScopedUsageLedgerStatus = "local" | "unsupported" | "loading" | "ready" | "failed";

export interface ScopedUsageLedgerState {
  readonly status: ScopedUsageLedgerStatus;
  readonly ledger: ScopedUsageLedger | null;
  /** Reads the target again with a fresh scan on every machine it covers. */
  readonly refresh: () => Promise<void>;
}

export interface ScopedUsageLedgerClient {
  queryScopedUsageLedger(target: UsageLedgerTarget, options?: { readonly refresh?: boolean }): Promise<ScopedUsageLedger | null>;
}

function targetKey(target: UsageLedgerTarget | null): string | null {
  if (target === null) return null;
  return "machine" in target ? `machine:${target.machine.nodeId}` : "fleet";
}

interface ScopedLedgerCache {
  readonly client: ScopedUsageLedgerClient | null;
  readonly answers: ReadonlyMap<string, ScopedUsageLedger | null>;
  readonly pending: ReadonlySet<string>;
}

const EMPTY_ANSWERS: ReadonlyMap<string, ScopedUsageLedger | null> = new Map();
const EMPTY_PENDING: ReadonlySet<string> = new Set();

/**
 * The scoped ledger for `target` (null: the connected host's own ledger applies). `supported` is the host's
 * remoteUsageLedger flag: null until the host answered, false for a host that would answer with its own ledger.
 */
export function useScopedUsageLedger(
  client: ScopedUsageLedgerClient | null,
  supported: boolean | null,
  target: UsageLedgerTarget | null,
  connection: boolean | number = true,
): ScopedUsageLedgerState {
  const connected = typeof connection === "number" ? connection >= 0 : connection;
  const connectionEpoch = typeof connection === "number" ? connection : connection ? 0 : -1;
  const key = targetKey(target);
  // Answers by target, scoped to the current client identity: swapping primary hosts clears previous answers
  // immediately, and an older read never overwrites what the newest request for its target answered.
  const [cache, setCache] = useState<ScopedLedgerCache>(() => ({
    client,
    answers: EMPTY_ANSWERS,
    pending: EMPTY_PENDING,
  }));
  const activeAnswers = cache.client === client ? cache.answers : EMPTY_ANSWERS;
  const activePending = cache.client === client ? cache.pending : EMPTY_PENDING;
  const sequence = useRef(0);
  const newest = useRef(new Map<string, number>());
  const latestClientRef = useRef(client);
  const prevEpochRef = useRef(connectionEpoch);

  const begin = (forClient: ScopedUsageLedgerClient, forKey: string): number => {
    if (latestClientRef.current !== forClient) {
      latestClientRef.current = forClient;
      newest.current.clear();
    }
    sequence.current += 1;
    newest.current.set(forKey, sequence.current);
    return sequence.current;
  };
  const settle = (forClient: ScopedUsageLedgerClient, forKey: string, request: number, ledger: ScopedUsageLedger | null) => {
    if (latestClientRef.current !== forClient || newest.current.get(forKey) !== request) return;
    setCache((previous) => {
      const baseAnswers = previous.client === forClient ? previous.answers : EMPTY_ANSWERS;
      const basePending = previous.client === forClient ? previous.pending : EMPTY_PENDING;
      const nextAnswers = new Map(baseAnswers);
      nextAnswers.set(forKey, ledger);
      let nextPending = basePending;
      if (basePending.has(forKey)) {
        const updated = new Set(basePending);
        updated.delete(forKey);
        nextPending = updated;
      }
      return { client: forClient, answers: nextAnswers, pending: nextPending };
    });
  };

  const refresh = async () => {
    if (client === null || target === null || key === null || supported !== true) return;
    const forClient = client;
    const request = begin(forClient, key);
    setCache((previous) => {
      const baseAnswers = previous.client === forClient ? previous.answers : EMPTY_ANSWERS;
      const basePending = previous.client === forClient ? previous.pending : EMPTY_PENDING;
      const nextPending = new Set(basePending);
      nextPending.add(key);
      return { client: forClient, answers: baseAnswers, pending: nextPending };
    });
    const ledger = await forClient.queryScopedUsageLedger(target, { refresh: true }).catch(() => null);
    settle(forClient, key, request, ledger);
  };

  // ratchet-allow react-effect-hooks -- reads the selected machine's or the fleet's ledger once per target, on host swap, and on reconnect recovery
  useEffect(() => {
    const clientChanged = latestClientRef.current !== client;
    if (clientChanged) {
      latestClientRef.current = client;
      newest.current.clear();
      setCache({ client, answers: EMPTY_ANSWERS, pending: EMPTY_PENDING });
    }
    const reconnected = connected && prevEpochRef.current !== connectionEpoch;
    prevEpochRef.current = connectionEpoch;
    if (client === null || target === null || key === null || supported !== true) return;
    if (!connected) return;
    const cachedAnswer = clientChanged ? undefined : activeAnswers.has(key) ? (activeAnswers.get(key) ?? null) : undefined;
    if (!clientChanged && reconnected && cachedAnswer !== null && cachedAnswer !== undefined) return;
    const forClient = client;
    const request = begin(forClient, key);
    void forClient
      .queryScopedUsageLedger(target)
      .catch(() => null)
      .then((ledger) => settle(forClient, key, request, ledger));
    // The target is read again only when its key, client, support flag, or connection epoch changes.
  }, [client, key, supported, connectionEpoch]);

  if (key === null) return { status: "local", ledger: null, refresh };
  if (supported === false) return { status: "unsupported", ledger: null, refresh };
  const current = activeAnswers.has(key) ? (activeAnswers.get(key) ?? null) : undefined;
  // A refresh keeps the last answer on screen until the new one arrives (the page's refresh button shows the wait).
  if (current === undefined || (activePending.has(key) && current === null)) return { status: "loading", ledger: null, refresh };
  return current === null ? { status: "failed", ledger: null, refresh } : { status: "ready", ledger: current, refresh };
}
