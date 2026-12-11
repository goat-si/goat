import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../connection/runtime";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/**
 * The paired host's `host_status.softDeleteReceipts` (0 wire frames: the session keeps the latest status). false means a
 * delete there is permanent; null while unknown (no status yet, or a host before the field, which keeps the 7-day default).
 */
export const readHostSoftDeleteReceiptsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read host soft delete",
  execute: Effect.fn("MobileHostSoftDelete.read")(function* (_input: Record<string, never> = {}) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)["goat2.softDeleteReceipts"];
    if (typeof method !== "function") return null;
    return yield* method(undefined).pipe(
      Effect.map((value) => (typeof value === "boolean" ? value : null)),
      Effect.catch(() => Effect.succeed(null)),
    );
  }),
});

