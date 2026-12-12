import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { OrchestrationProjectShell, ServerProvider } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../connection/runtime";

/** The session method packages/client-runtime/src/goat2/fleetFeed.ts serves (session.ts registers it). */
const GOAT2_MACHINE_NEW_THREAD_OPTIONS_METHOD = "goat2.machineNewThreadOptions";

export interface MachineNewThreadOptionsInput {
  readonly machine: { readonly nodeId: string; readonly name: string };
}

/** Another machine's projects and providers, in the shapes the phone's own lists use. */
export interface MachineNewThreadOptions {
  readonly projects: ReadonlyArray<OrchestrationProjectShell>;
  readonly providers: ReadonlyArray<ServerProvider>;
  readonly addProject: boolean;
}

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

function decodeOptions(value: unknown): MachineNewThreadOptions | null {
  if (typeof value !== "object" || value === null) return null;
  const record = value as Record<string, unknown>;
  if (!Array.isArray(record.projects) || !Array.isArray(record.providers)) return null;
  return {
    projects: record.projects as ReadonlyArray<OrchestrationProjectShell>,
    providers: record.providers as ReadonlyArray<ServerProvider>,
    addProject: record.addProject === true,
  };
}

/**
 * Asks the paired host (the command's environment) for a machine of its fleet's new thread options. Its refusal (the
 * machine is offline, runs an older GOAT 2, ...) fails the command with the host's own words.
 */
export const readMachineNewThreadOptionsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read another machine's new thread options",
  execute: Effect.fn("MobileMachineNewThreadOptions.read")(function* (
    input: MachineNewThreadOptionsInput,
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("The machine that relays it is not connected."));
    }
    const method = (session.value.client as unknown as DynamicClient)[
      GOAT2_MACHINE_NEW_THREAD_OPTIONS_METHOD
    ];
    if (typeof method !== "function") {
      return yield* Effect.fail(new Error("This connection cannot start threads on other machines."));
    }
    const value = yield* method({ machine: input.machine });
    const options = decodeOptions(value);
    if (options === null) {
      return yield* Effect.fail(new Error(`${input.machine.name} did not return its projects.`));
    }
    return options;
  }),
});
