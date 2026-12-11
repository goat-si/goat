// The phone_alert stream of one paired computer's session (capability phone_alerts/1), followed across reconnects
// like the dismissal stream (mobileNotificationDismissRuntime.ts). A computer without the capability sends none.
import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_PHONE_ALERTS_METHOD,
  GOAT2_PHONE_ALERTS_SUPPORTED_METHOD,
} from "@goat2/client-runtime/goat2/notifications";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import type { AtomRegistry } from "effect/reactivity";

import { connectionAtomRuntime } from "../../connection/runtime";
import { parsePhoneAlert, type PhoneAlert } from "./phoneAlerts";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>) | undefined
>;

/** Hands each phone alert of the computer's current session to onAlert until the returned stop is called. */
export function watchHostPhoneAlerts(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  onAlert: (alert: PhoneAlert) => void,
): () => void {
  const atom = connectionAtomRuntime.atom(
    Stream.unwrap(
      Effect.gen(function* () {
        const environments = yield* EnvironmentRegistry.EnvironmentRegistry;
        return environments.followStream(
          environmentId,
          Stream.unwrap(
            Effect.gen(function* () {
              const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
              return SubscriptionRef.changes(supervisor.session).pipe(
                Stream.switchMap((session) => {
                  if (Option.isNone(session)) return Stream.empty;
                  const client = session.value.client as unknown as DynamicClient;
                  const supported = client[GOAT2_PHONE_ALERTS_SUPPORTED_METHOD];
                  const subscribe = client[GOAT2_PHONE_ALERTS_METHOD];
                  if (typeof supported !== "function" || typeof subscribe !== "function") return Stream.empty;
                  return Stream.unwrap(
                    (supported() as Effect.Effect<unknown, unknown>).pipe(
                      Effect.map((served) =>
                        served === true
                          ? (subscribe() as Stream.Stream<unknown, unknown>).pipe(
                              Stream.tap((frame) =>
                                Effect.sync(() => {
                                  const alert = parsePhoneAlert(frame);
                                  if (alert !== null) onAlert(alert);
                                }),
                              ),
                              Stream.catch(() => Stream.empty),
                            )
                          : Stream.empty,
                      ),
                      Effect.catch(() => Effect.succeed(Stream.empty)),
                    ),
                  );
                }),
              );
            }),
          ),
        );
      }),
    ),
  );
  return registry.mount(atom);
}
