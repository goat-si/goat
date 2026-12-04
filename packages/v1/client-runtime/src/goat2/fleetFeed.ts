// The phone's fleet feed (PERF fleet). The whole-fleet "fleet" frame is resent on every machine reading (CPU, memory,
// lastSeenAt), so its bytes grow with machines x machines; the phone only reads who is in the fleet, their names and
// states (fleetInterest.ts, useFleetMachines fleetSnapshotEnvironments). "subscribe_fleet_summary" sends one compact
// list, then deltas only when a machine's membership, state or counts change (goat2-host-ws fleet_summary). A host
// without it (older than 2026-12-02) refuses it or answers nothing; the phone then reads the whole-fleet feed.
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { Duration, Effect, Stream } from "effect";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

/** A host with the summary feed answers at once; past this the phone falls back to the whole-fleet feed. */
export const FLEET_SUMMARY_FIRST_FRAME_MS = 5_000;

class FleetSummaryUnanswered {
  readonly _tag = "FleetSummaryUnanswered";
}

/** The fields of a machine the phone reads, as a FleetMachine (no reading; counts are not read on the phone). */
export function fleetMachineOfSummary(summary: FleetMachineSummary): FleetMachine {
  return {
    status: {
      machine: summary.machine,
      state: summary.state,
      ...(summary.path !== undefined ? { path: summary.path } : {}),
      ...(summary.lastSeenAt !== undefined ? { lastSeenAt: summary.lastSeenAt } : {}),
      ...(summary.version !== undefined ? { version: summary.version } : {}),
    },
    ...(summary.cached === true ? { cached: true } : {}),
  };
}

/** Calls onMachines with the fleet, sorted by node id like the host's own list, on subscribe and on each change. */
export function followGoat2Fleet(
  wire: Wire,
  onMachines: (machines: ReadonlyArray<FleetMachine>) => void,
  options?: { readonly firstFrameMs?: number },
): Effect.Effect<void, unknown> {
  const whole = wire.subscribe({ type: "subscribe_fleet" }).pipe(
    Stream.runForEach((frame) =>
      Effect.sync(() => {
        if (frame.type === "fleet") onMachines(frame.snapshot.machines);
      }),
    ),
  );
  let answered = false;
  const byNode = new Map<string, FleetMachineSummary>();
  const publish = () =>
    onMachines(
      [...byNode.values()]
        .sort((a, b) => (a.machine.nodeId < b.machine.nodeId ? -1 : a.machine.nodeId > b.machine.nodeId ? 1 : 0))
        .map(fleetMachineOfSummary),
    );
  const summary = wire.subscribe({ type: "subscribe_fleet_summary" }).pipe(
    Stream.runForEach((frame) =>
      Effect.sync(() => {
        if (frame.type === "fleet_summary") {
          answered = true;
          byNode.clear();
          for (const machine of frame.machines) byNode.set(machine.machine.nodeId, machine);
          publish();
        } else if (frame.type === "fleet_delta") {
          for (const machine of frame.updated ?? []) byNode.set(machine.machine.nodeId, machine);
          for (const nodeId of frame.removed ?? []) byNode.delete(nodeId);
          publish();
        }
      }),
    ),
  );
  const unanswered = Effect.sleep(Duration.millis(options?.firstFrameMs ?? FLEET_SUMMARY_FIRST_FRAME_MS)).pipe(
    Effect.flatMap(() => (answered ? Effect.never : Effect.fail(new FleetSummaryUnanswered()))),
  );
  return Effect.raceFirst(summary, unanswered).pipe(
    Effect.catch((error) =>
      error instanceof Goat2SubscriptionError || error instanceof FleetSummaryUnanswered ? whole : Effect.fail(error),
    ),
  );
}
