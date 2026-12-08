// The phone's fleet feed (PERF fleet). The whole-fleet "fleet" frame is resent on every machine reading (CPU, memory,
// lastSeenAt), so its bytes grow with machines x machines; the phone only reads who is in the fleet, their names and
// states (fleetInterest.ts, useFleetMachines fleetSnapshotEnvironments). "subscribe_fleet_summary" sends one compact
// list, then deltas only when a machine's membership, state or counts change (goat2-host-ws fleet_summary). A host
// without it (older than 2026-12-02) refuses it or answers nothing; the phone then reads the whole-fleet feed.
import {
  FLEET_SUMMARY_FIRST_FRAME_MS,
  applyFleetSummaryFrame,
  createFleetSummaryState,
  fleetMachineOfSummary,
} from "@goat2/client";
import type { FleetMachine } from "@goat2/contracts-rs";
import { Duration, Effect, Stream } from "effect";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

export { FLEET_SUMMARY_FIRST_FRAME_MS, fleetMachineOfSummary };

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

class FleetSummaryUnanswered {
  readonly _tag = "FleetSummaryUnanswered";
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
  const state = createFleetSummaryState();
  const summary = wire.subscribe({ type: "subscribe_fleet_summary" }).pipe(
    Stream.runForEach((frame) =>
      Effect.sync(() => {
        const next = applyFleetSummaryFrame(state, frame);
        if (next === null) return;
        if (next.answered) answered = true;
        onMachines(next.machines);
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
