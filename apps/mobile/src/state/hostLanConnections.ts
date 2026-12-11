import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import type { LanConnectionsStatus } from "@goat2/client";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../connection/runtime";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/** The paired host's direct connections status as the phone last saw it (Part 8 TS-4). */
export type HostLanConnectionsRead =
  | { readonly known: false }
  | { readonly known: true; readonly lan: LanConnectionsStatus | null };

const UNKNOWN: HostLanConnectionsRead = { known: false };

/**
 * `host_status.lanConnections` of the paired host (0 wire frames: the session keeps the latest status). Unknown with no
 * session, before a status or from a session without the method; null lan from a host without the switch.
 */
export const readHostLanConnectionsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read host direct connections",
  execute: Effect.fn("MobileHostLanConnections.read")(function* (_input: Record<string, never> = {}) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return UNKNOWN;
    const method = (session.value.client as unknown as DynamicClient)["goat2.lanConnections"];
    if (typeof method !== "function") return UNKNOWN;
    return yield* method(undefined).pipe(
      Effect.map((value): HostLanConnectionsRead => {
        if (typeof value !== "object" || value === null || (value as { known?: unknown }).known !== true) return UNKNOWN;
        return value as HostLanConnectionsRead;
      }),
      Effect.catch(() => Effect.succeed(UNKNOWN)),
    );
  }),
});
