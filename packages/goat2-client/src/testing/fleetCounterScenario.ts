import type { FleetMachineSummary, ThreadCounters } from "@goat2/contracts-rs";
import type { FleetSummaryFrame } from "../fleet.ts";

/**
 * One wire scenario of a peer's authoritative `ThreadCounters` (#4495, `FleetMachineSummary.counters`) that every client
 * replays: client-runtime's fleet session, Mobile's machine rows and Web's sidebar must show `expected` after each frame,
 * so Mobile and Web agree at every `(storeEpoch, counterSeq)`. It covers an in-order step, an out-of-order lower
 * `counterSeq`, a rebuilt store (new `storeEpoch`) and a late frame of the retired epoch.
 */
export const COUNTER_SCENARIO_LOCAL = { nodeId: "paired", name: "Paired" } as const;
export const COUNTER_SCENARIO_PEER = { nodeId: "peer-1", name: "Peer one" } as const;

export interface CounterScenarioStep {
  readonly label: string;
  readonly frame: FleetSummaryFrame;
  /** The peer's counters every client holds after this frame. */
  readonly expected: ThreadCounters;
}

function counters(
  storeEpoch: string,
  counterSeq: number,
  running: number,
  attention: number,
  completed: number,
  completedUnread: number,
  failed: number,
  total: number,
): ThreadCounters {
  return { storeEpoch, counterSeq, running, attention, completed, completedUnread, failed, total };
}

/** The peer's summary as the host sends it: top-level running/waiting from the same tally as `counters`. */
export function counterScenarioPeer(tally: ThreadCounters): FleetMachineSummary {
  return {
    machine: COUNTER_SCENARIO_PEER,
    state: "online",
    running: tally.running,
    waiting: tally.attention,
    threads: tally.running + tally.attention,
    agents: 1,
    lastSeenAt: "2026-12-08T00:00:00Z",
    counters: tally,
  };
}

const first = counters("epoch-a", 10, 2, 1, 4, 1, 0, 9);
const second = counters("epoch-a", 12, 1, 1, 5, 2, 1, 9);
const stale = counters("epoch-a", 11, 3, 0, 3, 0, 0, 9);
const rebuilt = counters("epoch-b", 1, 0, 0, 6, 0, 1, 9);
const lateRetired = counters("epoch-a", 13, 4, 2, 2, 1, 0, 9);
const next = counters("epoch-b", 2, 1, 0, 5, 0, 1, 9);

export const COUNTER_SCENARIO: ReadonlyArray<CounterScenarioStep> = [
  {
    label: "first summary",
    frame: {
      type: "fleet_summary",
      machines: [{ machine: COUNTER_SCENARIO_LOCAL, state: "online" }, counterScenarioPeer(first)],
    },
    expected: first,
  },
  { label: "next counterSeq", frame: { type: "fleet_delta", updated: [counterScenarioPeer(second)] }, expected: second },
  { label: "out-of-order lower counterSeq", frame: { type: "fleet_delta", updated: [counterScenarioPeer(stale)] }, expected: second },
  { label: "rebuilt store, new storeEpoch", frame: { type: "fleet_delta", updated: [counterScenarioPeer(rebuilt)] }, expected: rebuilt },
  { label: "late frame of the retired epoch", frame: { type: "fleet_delta", updated: [counterScenarioPeer(lateRetired)] }, expected: rebuilt },
  { label: "next counterSeq in the new epoch", frame: { type: "fleet_delta", updated: [counterScenarioPeer(next)] }, expected: next },
];
