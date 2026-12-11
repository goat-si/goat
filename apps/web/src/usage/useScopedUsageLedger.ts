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

/**
 * The scoped ledger for `target` (null: the connected host's own ledger applies). `supported` is the host's
 * remoteUsageLedger flag: null until the host answered, false for a host that would answer with its own ledger.
 */
export function useScopedUsageLedger(
  client: ScopedUsageLedgerClient | null,
  supported: boolean | null,
  target: UsageLedgerTarget | null,
): ScopedUsageLedgerState {
  const key = targetKey(target);
  // Answers by target, and the newest request per target: an older read (another target's refresh, or the first
  // read of this target after a newer refresh) never overwrites what the newest request for its target answered.
  const [answers, setAnswers] = useState<ReadonlyMap<string, ScopedUsageLedger | null>>(() => new Map());
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  const sequence = useRef(0);
  const newest = useRef(new Map<string, number>());

  const begin = (forKey: string): number => {
    sequence.current += 1;
    newest.current.set(forKey, sequence.current);
    return sequence.current;
  };
  const settle = (forKey: string, request: number, ledger: ScopedUsageLedger | null) => {
    if (newest.current.get(forKey) !== request) return;
    setAnswers((previous) => new Map(previous).set(forKey, ledger));
    setPending((previous) => {
      if (!previous.has(forKey)) return previous;
      const next = new Set(previous);
      next.delete(forKey);
      return next;
    });
  };

  const refresh = async () => {
    if (client === null || target === null || key === null || supported !== true) return;
    const request = begin(key);
    setPending((previous) => new Set(previous).add(key));
    settle(key, request, await client.queryScopedUsageLedger(target, { refresh: true }));
  };

  // ratchet-allow react-effect-hooks -- reads the selected machine's or the fleet's ledger once per target, never on a timer
  useEffect(() => {
    if (client === null || target === null || key === null || supported !== true) return;
    const request = begin(key);
    void client.queryScopedUsageLedger(target).then((ledger) => settle(key, request, ledger));
    // The target is read again only when its key changes; the object itself is rebuilt on every render.
  }, [client, key, supported]);

  if (key === null) return { status: "local", ledger: null, refresh };
  if (supported === false) return { status: "unsupported", ledger: null, refresh };
  const current = answers.has(key) ? (answers.get(key) ?? null) : undefined;
  // A refresh keeps the last answer on screen until the new one arrives (the page's refresh button shows the wait).
  if (current === undefined || (pending.has(key) && current === null)) return { status: "loading", ledger: null, refresh };
  return current === null ? { status: "failed", ledger: null, refresh } : { status: "ready", ledger: current, refresh };
}
