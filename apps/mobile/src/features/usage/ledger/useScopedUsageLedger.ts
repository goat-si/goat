// Another machine's CLI token and cost ledger, or every machine a connected host reaches, merged (query_usage with
// machine or fleet, host status remoteUsageLedger). Read once per target and host while Tokens & cost shows it, and
// again on pull to refresh; nothing polls. The connected-machines view keeps reading each environment's own summary.
import type { ScopedUsageLedger } from "@goat2/client";
import type {
  Goat2ScopedUsageLedgerResult,
  Goat2UsageLedgerTarget,
} from "@goat2/client-runtime/goat2/usage-ledger";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";

import type { ScopedUsageLedgerReader } from "../../../state/scopedUsageLedger";
import type { UsageLedgerMachineReport } from "./scopedLedgerView";

/** local: the connected-machines view applies; unsupported: no connected host can read other machines' ledgers. */
export type ScopedUsageLedgerStatus = "local" | "unsupported" | "loading" | "ready" | "failed";

export interface ScopedUsageLedgerHost {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}

export interface ScopedUsageLedgerState {
  readonly status: ScopedUsageLedgerStatus;
  readonly ledger: ScopedUsageLedger | null;
  /** The host that answered (ready and failed), or that was asked first (unsupported). */
  readonly via: ScopedUsageLedgerHost | null;
  /** The machines of the latest fleet answer, for the machine picker. */
  readonly machines: readonly UsageLedgerMachineReport[];
  readonly fleetVia: ScopedUsageLedgerHost | null;
  readonly refreshing: boolean;
  /** Reads the target again with a fresh scan on every machine it covers. */
  readonly refresh: () => Promise<void>;
}

interface Answer {
  readonly result: Goat2ScopedUsageLedgerResult;
  readonly via: ScopedUsageLedgerHost | null;
}

function targetKey(target: Goat2UsageLedgerTarget): string {
  return "machine" in target ? `machine:${target.machine.nodeId}` : "fleet";
}

/**
 * Asks the hosts in order and keeps the first that can read other machines' ledgers: a phone may connect to an
 * older host first and a current one after it.
 */
async function readThroughFirstHost(
  read: ScopedUsageLedgerReader,
  hosts: readonly ScopedUsageLedgerHost[],
  target: Goat2UsageLedgerTarget,
  refresh: boolean,
): Promise<Answer> {
  for (const host of hosts) {
    const result = await read(host.environmentId, { target, ...(refresh ? { refresh: true } : {}) });
    if (result.status !== "unsupported") return { result, via: host };
  }
  return { result: { status: "unsupported" }, via: hosts[0] ?? null };
}

export function useScopedUsageLedger(
  read: ScopedUsageLedgerReader,
  hosts: readonly ScopedUsageLedgerHost[],
  target: Goat2UsageLedgerTarget | null,
): ScopedUsageLedgerState {
  const hostsKey = hosts.map((host) => host.environmentId).join("|");
  const key = target === null ? null : `${targetKey(target)}@${hostsKey}`;
  const fleetKey = `fleet@${hostsKey}`;
  // Answers by target and hosts, and the newest request per key: an older read never overwrites a newer one.
  const [answers, setAnswers] = useState<ReadonlyMap<string, Answer>>(() => new Map());
  const [pending, setPending] = useState<ReadonlySet<string>>(() => new Set());
  // The key the latest selection read started for; until the read for a new key starts, nothing cached shows.
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const sequence = useRef(0);
  const newest = useRef(new Map<string, number>());
  const mounted = useRef(true);

  // A selection reads afresh: an earlier answer for the same target is dropped, so a machine that went offline since
  // never shows its old numbers as current. A refresh keeps the answer on screen until the new one arrives.
  const begin = (forKey: string, keepAnswer: boolean): number => {
    sequence.current += 1;
    newest.current.set(forKey, sequence.current);
    setPending((previous) => new Set(previous).add(forKey));
    if (!keepAnswer) {
      setSelectedKey(forKey);
      setAnswers((previous) => {
        if (!previous.has(forKey)) return previous;
        const next = new Map(previous);
        next.delete(forKey);
        return next;
      });
    }
    return sequence.current;
  };
  const settle = (forKey: string, request: number, answer: Answer) => {
    if (!mounted.current || newest.current.get(forKey) !== request) return;
    setAnswers((previous) => new Map(previous).set(forKey, answer));
    setPending((previous) => {
      if (!previous.has(forKey)) return previous;
      const next = new Set(previous);
      next.delete(forKey);
      return next;
    });
  };

  const run = (forKey: string, forTarget: Goat2UsageLedgerTarget, refresh: boolean) => {
    const request = begin(forKey, refresh);
    return readThroughFirstHost(read, hosts, forTarget, refresh).then((answer) =>
      settle(forKey, request, answer),
    );
  };

  // ratchet-allow react-effect-hooks -- reads the selected machine's or the fleet's ledger once per target and host set, never on a timer
  useEffect(() => {
    mounted.current = true;
    if (target === null || key === null || hosts.length === 0) return;
    void run(key, target, false);
    // The target is read again only when its key changes; the objects are rebuilt on every render.
  }, [key]);

  // ratchet-allow react-effect-hooks -- drops answers that land after the screen left
  useEffect(
    () => () => {
      mounted.current = false;
    },
    [],
  );

  const fleetAnswer = answers.get(fleetKey);
  const machines =
    fleetAnswer?.result.status === "ready" ? fleetAnswer.result.ledger.scope.machines : [];
  const refresh = async () => {
    if (target === null || key === null || hosts.length === 0) return;
    await run(key, target, true);
  };
  const base = { machines, fleetVia: fleetAnswer?.via ?? null, refresh, refreshing: key !== null && pending.has(key) };

  if (key === null) return { ...base, status: "local", ledger: null, via: null };
  if (hosts.length === 0) return { ...base, status: "unsupported", ledger: null, via: null };
  const current = selectedKey === key ? answers.get(key) : undefined;
  // A refresh keeps the last answer on screen until the new one arrives.
  if (current === undefined) return { ...base, status: "loading", ledger: null, via: null };
  const { result, via } = current;
  if (result.status === "ready") return { ...base, status: "ready", ledger: result.ledger, via };
  if (pending.has(key)) return { ...base, status: "loading", ledger: null, via };
  return { ...base, status: result.status, ledger: null, via };
}
