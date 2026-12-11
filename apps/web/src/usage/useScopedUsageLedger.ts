// The CLI token and cost ledger of another machine, or of the whole fleet merged (query_usage with machine or fleet,
// host status remoteUsageLedger). Read once per target while Tokens & cost shows it and again on Refresh; nothing
// polls. The connected host's own ledger keeps its live feed (subscribe_usage) and never goes through here.
import { useEffect, useState } from "react";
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

interface Answer {
  readonly key: string;
  readonly ledger: ScopedUsageLedger | null;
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
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [pending, setPending] = useState<string | null>(null);

  const read = async (refresh: boolean) => {
    if (client === null || target === null || key === null || supported !== true) return;
    setPending(key);
    const ledger = await client.queryScopedUsageLedger(target, refresh ? { refresh: true } : {});
    setAnswer({ key, ledger });
    setPending((current) => (current === key ? null : current));
  };

  // ratchet-allow react-effect-hooks -- reads the selected machine's or the fleet's ledger once per target, never on a timer
  useEffect(() => {
    if (client === null || target === null || key === null || supported !== true) return;
    let live = true;
    void client.queryScopedUsageLedger(target).then((ledger) => {
      if (live) setAnswer({ key, ledger });
    });
    return () => {
      live = false;
    };
    // The target is read again only when its key changes; the object itself is rebuilt on every render.
  }, [client, key, supported]);

  const refresh = () => read(true);
  if (key === null) return { status: "local", ledger: null, refresh };
  if (supported === false) return { status: "unsupported", ledger: null, refresh };
  const current = answer !== null && answer.key === key ? answer : null;
  if (current === null || pending === key) return { status: "loading", ledger: current?.ledger ?? null, refresh };
  return current.ledger === null ? { status: "failed", ledger: null, refresh } : { status: "ready", ledger: current.ledger, refresh };
}
