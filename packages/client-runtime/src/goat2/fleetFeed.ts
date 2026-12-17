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
import type { OrchestrationProjectShell, ServerProvider } from "@goat2/contracts";
import type { FleetMachine, MachineNewThreadOptions, MachineRef } from "@goat2/contracts-rs";
import { Duration, Effect, Stream } from "effect";
import { toV1ServerProvider } from "./providersConfig.ts";
import { rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import { realProjectShells } from "./shellProjection.ts";
import { Goat2SubscriptionError, Goat2WireError, type makeGoat2Wire } from "./wire.ts";

export { FLEET_SUMMARY_FIRST_FRAME_MS, fleetMachineOfSummary };

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

class FleetSummaryUnanswered {
  readonly _tag = "FleetSummaryUnanswered";
}

/** Calls onMachines with the fleet, sorted by node id like the host's own list, on subscribe and on each change. */
export function followGoat2Fleet(
  wire: Wire,
  onMachines: (machines: ReadonlyArray<FleetMachine>, homeNodeId: string | null | undefined) => void,
  options?: { readonly firstFrameMs?: number },
): Effect.Effect<void, unknown> {
  const whole = wire.subscribe({ type: "subscribe_fleet" }).pipe(
    Stream.runForEach((frame) =>
      Effect.sync(() => {
        if (frame.type !== "fleet") return;
        const { machines, home, controlPlane } = frame.snapshot;
        onMachines(machines, home?.nodeId ?? controlPlane?.homeNodeId ?? null);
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
        // A provisional delta can populate counts but cannot establish this socket's Home.
        onMachines(next.machines, answered ? next.homeNodeId : undefined);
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

// The phone's view of another machine for a new thread (owner P0 2026-12-12: New Thread listed only the machines
// paired to the phone). The paired host relays get_machine_new_thread_options to a machine of its fleet (the phone
// socket allows it with orchestration:read, phone_policy.rs) and answers with that machine's projects, providers and
// Git projects, the same answer the desktop's Run on picker reads (apps/web/src/NewThreadMachinePicker.tsx). They
// come back in the shapes the phone's own projects and provider list already use.

export const GOAT2_MACHINE_NEW_THREAD_OPTIONS_METHOD = "goat2.machineNewThreadOptions" as const;

export interface Goat2MachineNewThreadOptionsInput {
  readonly machine: MachineRef;
}

export interface Goat2MachineNewThreadOptions {
  readonly machine: MachineRef;
  /** The machine's projects that are neither archived nor deleted. */
  readonly projects: ReadonlyArray<OrchestrationProjectShell>;
  readonly providers: ReadonlyArray<ServerProvider>;
  /** Projects whose folders are inside a Git working tree on that machine. */
  readonly worktreeProjectIds: ReadonlyArray<string>;
  /** That machine takes Add project from the paired host's own UI (MachineNewThreadOptions.addProject). */
  readonly addProject: boolean;
}

export function toGoat2MachineNewThreadOptions(
  machine: MachineRef,
  options: MachineNewThreadOptions,
): Goat2MachineNewThreadOptions {
  const providers: ServerProvider[] = [];
  for (const entry of Array.isArray(options.providers) ? options.providers : []) {
    try {
      providers.push(toV1ServerProvider(entry));
    } catch {
      console.warn("[goat2] Skipping a malformed provider entry from another machine");
    }
  }
  const listed = Array.isArray(options.projects) ? options.projects : [];
  return {
    machine,
    projects: realProjectShells(listed.filter((project) => !project.archivedAt)),
    providers,
    worktreeProjectIds: Array.isArray(options.worktreeProjectIds) ? options.worktreeProjectIds : [],
    addProject: options.addProject === true,
  };
}

/** Reads another machine's new thread options through the paired host; a refusal keeps the host's reason. */
export function readGoat2MachineNewThreadOptions(wire: Wire, input: Goat2MachineNewThreadOptionsInput) {
  return wire.command({ type: "get_machine_new_thread_options", machine: input.machine }).pipe(
    Effect.flatMap((value) => {
      const options = value?.machineNewThreadOptions;
      if (!options) {
        return Effect.fail(
          new Goat2WireError({
            message: `${input.machine.name || input.machine.nodeId} did not return its projects and models`,
          }),
        );
      }
      // A thread started there later is addressed by node id; keep its name for the start frame.
      rememberRemoteMachine(wire, input.machine);
      return Effect.succeed(toGoat2MachineNewThreadOptions(input.machine, options));
    }),
  );
}
