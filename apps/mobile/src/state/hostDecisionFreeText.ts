import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../connection/runtime";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/**
 * The paired host's `host_status.decisionFreeText` (0 wire frames: the session keeps the latest status): true when it
 * takes a durable decision answered in the person's own words. false while unknown (no status yet, or a host before
 * the field), so the decision card stays choice-only.
 */
export const readHostDecisionFreeTextCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read host decision free text",
  execute: Effect.fn("MobileHostDecisionFreeText.read")(function* (_input: Record<string, never> = {}) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return false;
    const method = (session.value.client as unknown as DynamicClient)["goat2.decisionFreeText"];
    if (typeof method !== "function") return false;
    return yield* method(undefined).pipe(
      Effect.map((value) => value === true),
      Effect.catch(() => Effect.succeed(false)),
    );
  }),
});
