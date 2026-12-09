import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

/** packages/v1/client-runtime/src/goat2/serverUpdateMethods.ts GOAT2_SERVER_UPDATE_CHECK_METHOD. */
const SERVER_UPDATE_CHECK_METHOD = "goat2.serverUpdateCheck";

export const SERVER_UPDATE_UNKNOWN_MESSAGE =
  "This machine cannot tell the app about its updates. Update GOAT on that machine.";

/**
 * The newer GOAT release the connected host would install, or null when it is current. The host answers itself over
 * the authenticated connection (#4771); a host that cannot is reported as such, never guessed from public pages.
 */
export function readServerUpdate(client: DynamicClient): Effect.Effect<string | null, Error> {
  const method = client[SERVER_UPDATE_CHECK_METHOD];
  if (typeof method !== "function") return Effect.fail(new Error(SERVER_UPDATE_UNKNOWN_MESSAGE));
  return method(undefined).pipe(
    Effect.mapError((cause) => (cause instanceof Error ? cause : new Error("Could not check for updates."))),
    Effect.flatMap((value) => {
      const answer = value as { readonly supported?: boolean; readonly availableVersion?: string | null } | undefined;
      return answer?.supported === true
        ? Effect.succeed(answer.availableVersion ?? null)
        : Effect.fail(new Error(SERVER_UPDATE_UNKNOWN_MESSAGE));
    }),
    Effect.timeoutOrElse({
      duration: "20 seconds",
      orElse: () => Effect.fail(new Error("Checking for updates timed out. Try again.")),
    }),
  );
}

export const checkEnvironmentUpdateCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "check environment update",
  execute: Effect.fn("mobile.checkEnvironmentUpdate")(function* (_input: void) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return yield* Effect.fail(new Error("Machine is not connected."));
    return yield* readServerUpdate(session.value.client as unknown as DynamicClient);
  }),
});
