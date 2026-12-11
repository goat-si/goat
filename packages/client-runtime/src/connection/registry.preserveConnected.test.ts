import { EnvironmentId } from "@goat2/contracts";
import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";

import { HubProxyConnectionProfile, HubProxyConnectionRegistration } from "./catalog.ts";
import { HubProxyConnectionTarget } from "./model.ts";
import * as EnvironmentRegistry from "./registry.ts";
import { connectionRoutes } from "./routes.ts";
import {
  awaitConnectionState,
  BEARER_CREDENTIAL,
  BEARER_PROFILE,
  BEARER_TARGET,
  makeHarness,
} from "./registry.testkit.ts";

it.effect(
  "preserves an already-connected supervisor and session when a secondary route is registered",
  () =>
    Effect.gen(function* () {
      const harness = yield* makeHarness(
        [BEARER_TARGET],
        [BEARER_PROFILE],
        [[BEARER_TARGET.connectionId, BEARER_CREDENTIAL]],
      );
      yield* Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        yield* registry.start;
        yield* awaitConnectionState(
          registry,
          BEARER_TARGET.environmentId,
          (state) => state.phase === "connected",
        );
        const sessionsBefore = (yield* Ref.get(harness.sessions)).length;
        const secondaryTarget = new HubProxyConnectionTarget({
          environmentId: BEARER_TARGET.environmentId,
          label: BEARER_TARGET.label,
          connectionId: `hub-proxy:hub-1:${BEARER_TARGET.environmentId}`,
        });
        const secondaryProfile = new HubProxyConnectionProfile({
          connectionId: secondaryTarget.connectionId,
          environmentId: BEARER_TARGET.environmentId,
          label: BEARER_TARGET.label,
          hubEnvironmentId: EnvironmentId.make("hub-1"),
          hubConnectionId: "hub-1-connection",
          nodeId: "node-1",
        });
        yield* registry.register(
          new HubProxyConnectionRegistration({
            target: secondaryTarget,
            profile: secondaryProfile,
          }),
        );
        const stateAfter = yield* registry.state(BEARER_TARGET.environmentId);
        expect(stateAfter.phase).toBe("connected");
        expect((yield* Ref.get(harness.sessions)).length).toBe(sessionsBefore);
        const entry = (yield* SubscriptionRef.get(registry.entries)).get(
          BEARER_TARGET.environmentId,
        );
        expect(entry ? connectionRoutes(entry).length : 0).toBe(2);
      }).pipe(Effect.provide(harness.layer), Effect.scoped);
    }),
);
