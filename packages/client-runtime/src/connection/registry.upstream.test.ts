import { vi } from "vite-plus/test";
vi.mock("@goat/shared/goatConnect", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat/shared/goatConnect")>()),
  isGoatConnectEnabled: () => true,
}));
import {
  ORCHESTRATION_PROTOCOL_VERSION,
  type ServerConfig,
  type ServerConfigStreamEvent,
} from "@goat/contracts";
import type { RelayEnvironmentStatusResponse } from "@goat/contracts/relay";
import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import * as TestClock from "effect/testing/TestClock";

import { BearerConnectionProfile, RelayConnectionRegistration } from "./catalog.ts";
import { BearerConnectionTarget, ConnectionBlockedError, RelayConnectionTarget } from "./model.ts";
import * as EnvironmentRegistry from "./registry.ts";
import * as EnvironmentSupervisor from "./supervisor.ts";
import { watchDiscoveredCompatibility } from "./layer.ts";
import * as RelayEnvironmentDiscovery from "../relay/discovery.ts";
import { RELAY_TARGET, awaitConnectionState, makeHarness } from "./registry.testkit.ts";

describe("EnvironmentRegistry upstream regressions", () => {
  it.effect("a fresh health check reconnects a relay environment with a learned route", () =>
    Effect.gen(function* () {
      const { environmentId, label } = RELAY_TARGET;
      const connectionId = `learned:${environmentId}:https://fixture.tail1234.ts.net`;
      const learned = new BearerConnectionTarget({ environmentId, label, connectionId });
      const profile = new BearerConnectionProfile({
        environmentId,
        label,
        connectionId,
        httpBaseUrl: "https://fixture.tail1234.ts.net/",
        wsBaseUrl: "wss://fixture.tail1234.ts.net/",
        learned: true,
        authorization: "t3-connect",
      });
      const rejection = yield* Ref.make<ConnectionBlockedError | undefined>(
        new ConnectionBlockedError({
          reason: "unsupported",
          detail: "This client requires a newer server.",
        }),
      );
      const harness = yield* makeHarness([learned, RELAY_TARGET], [profile], [], {
        beforePrepareRoute: () => Ref.get(rejection),
      });
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* awaitConnectionState(
          registry,
          environmentId,
          (state) => !state.desired && state.phase === "available",
        );

        yield* Ref.set(rejection, undefined);
        const endpoint = {
          httpBaseUrl: "https://relay.example.test",
          wsBaseUrl: "wss://relay.example.test",
          providerKind: "manual" as const,
        };
        const checkedAt = "2026-09-15T00:00:00Z";
        const status: RelayEnvironmentStatusResponse = {
          environmentId,
          endpoint,
          status: "online",
          checkedAt,
          descriptor: {
            environmentId,
            label,
            platform: { os: "linux", arch: "x64" },
            serverVersion: "1.0.0",
            orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
            capabilities: { repositoryIdentity: true },
          },
        };
        yield* watchDiscoveredCompatibility().pipe(
          Effect.provideService(
            RelayEnvironmentDiscovery.RelayEnvironmentDiscovery,
            RelayEnvironmentDiscovery.RelayEnvironmentDiscovery.of({
              state:
                yield* SubscriptionRef.make<RelayEnvironmentDiscovery.RelayEnvironmentDiscoveryState>(
                  {
                    ...RelayEnvironmentDiscovery.EMPTY_RELAY_ENVIRONMENT_DISCOVERY_STATE,
                    environments: new Map([
                      [
                        environmentId,
                        {
                          environment: { environmentId, label, endpoint, linkedAt: checkedAt },
                          availability: "online",
                          status: Option.some(status),
                          error: Option.none(),
                        },
                      ],
                    ]),
                  },
                ),
              refresh: Effect.void,
            }),
          ),
          Effect.forkScoped,
        );
        yield* awaitConnectionState(
          registry,
          environmentId,
          (state) => state.phase === "connected",
        );
        expect(
          (yield* SubscriptionRef.get(registry.entries)).get(environmentId)?.unsupportedReason,
        ).toBeUndefined();
      }).pipe(Effect.provide(harness.layer), Effect.scoped);
    }),
  );

  it.effect("keeps durable streams on the same supervisor across in-place catalog updates", () =>
    Effect.gen(function* () {
      const environmentId = RELAY_TARGET.environmentId;
      const harness = yield* makeHarness([RELAY_TARGET], [], [], {
        configEvents: Stream.fromEffect(
          Effect.sleep("1 second").pipe(
            Effect.as({
              version: 1,
              type: "snapshot",
              config: {
                directEndpoints: [{ kind: "lan", httpBaseUrl: "http://192.168.1.10:3773/" }],
              } as unknown as ServerConfig,
            } satisfies ServerConfigStreamEvent),
          ),
        ),
      });
      const afterClockTick = <A, E>(effect: Effect.Effect<A, E>) =>
        Effect.gen(function* () {
          const fiber = yield* Effect.forkChild(Effect.andThen(Effect.sleep("1 second"), effect));
          yield* TestClock.adjust("1 second");
          return yield* Fiber.join(fiber);
        });

      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        const firstStarted = yield* Deferred.make<void>();
        const replaced = yield* Deferred.make<void>();
        const started = yield* Ref.make<
          ReadonlyArray<EnvironmentSupervisor.EnvironmentSupervisor["Service"]>
        >([]);
        yield* registry.start;
        yield* awaitConnectionState(
          registry,
          environmentId,
          (state) => state.phase === "connected",
        );

        yield* registry
          .followStream(
            environmentId,
            Stream.unwrap(
              EnvironmentSupervisor.EnvironmentSupervisor.pipe(
                Effect.tap((supervisor) =>
                  Ref.updateAndGet(started, (current) => [...current, supervisor]).pipe(
                    Effect.flatMap((current) =>
                      Deferred.succeed(
                        current[0] === supervisor ? firstStarted : replaced,
                        undefined,
                      ),
                    ),
                  ),
                ),
                Effect.as(Stream.never),
              ),
            ),
          )
          .pipe(Stream.runDrain, Effect.forkScoped);
        yield* Deferred.await(firstStarted);

        yield* TestClock.adjust("1 second");
        expect(
          (yield* SubscriptionRef.get(registry.entries)).get(environmentId)?.alternateRoutes,
        ).toHaveLength(1);
        yield* afterClockTick(registry.setEnabled(environmentId, false));
        yield* afterClockTick(
          registry.setCompatibility(
            environmentId,
            new ConnectionBlockedError({ reason: "unsupported", detail: "Server is too new." }),
          ),
        );
        expect(yield* Ref.get(started)).toHaveLength(1);

        yield* registry.register(
          new RelayConnectionRegistration({
            target: new RelayConnectionTarget({ ...RELAY_TARGET, label: "Replacement" }),
          }),
        );
        yield* Deferred.await(replaced);
        const supervisors = yield* Ref.get(started);
        expect(supervisors).toHaveLength(2);
        expect(supervisors[1]).not.toBe(supervisors[0]);
      }).pipe(Effect.provide(harness.layer), Effect.scoped);
    }),
  );
});
