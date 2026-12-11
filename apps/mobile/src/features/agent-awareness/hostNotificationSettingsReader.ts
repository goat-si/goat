// The paired computer's notification settings over the GOAT 2 session (goat2.notifications.get / update), for
// Settings › Notifications. Phone alerts themselves are decided on the computer (hostPhoneAlerts.ts).
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { connectionAtomRuntime } from "../../connection/runtime";

type DynamicClient = Record<string, ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined>;

export const callGoat2NotificationsCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "host notification settings",
  execute: Effect.fn("MobileHostNotifications.call")(function* (input: {
    readonly method: string;
    readonly payload?: unknown;
  }) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) return null;
    const method = (session.value.client as unknown as DynamicClient)[input.method];
    if (typeof method !== "function") return null;
    return yield* method(input.payload).pipe(Effect.catch(() => Effect.succeed(null)));
  }),
});
