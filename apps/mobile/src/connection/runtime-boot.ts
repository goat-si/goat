import { Connectivity, type NetworkStatus } from "@goat2/client-runtime/connection";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";

/**
 * Coalesces duplicate `connectivity.status` reads strictly during initial connection layer boot
 * (`EnvironmentRegistry.makeWithOptions` -> `registry.start` -> `EnvironmentSupervisor.make`)
 * so the first host dial does not wait on a second serial native `Network.getNetworkStateAsync()`
 * IPC. Disabled immediately when the wrapped layer finishes building (or closes), with zero
 * cross-wake TTL, passive invalidation on any `connectivity.changes` event, and never caching
 * `"unknown"`.
 */
export function withBootConnectivityCoalescing<ROut, E, RIn>(
  layer: Layer.Layer<ROut, E, RIn | Connectivity.Connectivity>,
): Layer.Layer<ROut, E, RIn | Connectivity.Connectivity> {
  return Layer.suspend(() => {
    let bootActive = true;
    let bootStatus: NetworkStatus | null = null;
    let generation = 0;
    const endBoot = () => {
      bootActive = false;
      bootStatus = null;
    };
    const layerBootConnectivity = Layer.effect(
      Connectivity.Connectivity,
      Effect.gen(function* () {
        const connectivity = yield* Connectivity.Connectivity;
        yield* Effect.addFinalizer(() => Effect.sync(endBoot));
        const status: Effect.Effect<NetworkStatus> = Effect.gen(function* () {
          if (!bootActive) return yield* connectivity.status;
          if (bootStatus !== null) return bootStatus;
          const startGen = generation;
          const live = yield* connectivity.status;
          if (bootActive && live !== "unknown" && generation === startGen) {
            bootStatus = live;
          }
          return live;
        });
        const changes = connectivity.changes.pipe(
          Stream.tap(() =>
            Effect.sync(() => {
              generation += 1;
              bootStatus = null;
            }),
          ),
        );
        return Connectivity.Connectivity.of({ status, changes });
      }),
    );
    const layerEndBoot = Layer.effectDiscard(Effect.sync(endBoot));
    return layerEndBoot.pipe(Layer.provideMerge(layer), Layer.provide(layerBootConnectivity));
  });
}

/**
 * Forks a side-effect-only layer into the enclosing `Scope` so slow startup I/O (such as Keychain
 * reads for presence reporting) does not block `connectionAtomRuntime` / `catalog.isReady`, while
 * keeping exact `Scope` finalizer and interruption lifetimes and logging any unexpected failure.
 */
export function forkLayerInScope<E, RIn>(
  layer: Layer.Layer<never, E, RIn>,
  label = "Deferred connection runtime layer failed during startup.",
): Layer.Layer<never, never, RIn> {
  return Layer.effectDiscard(
    Effect.gen(function* () {
      const scope = yield* Scope.Scope;
      yield* Layer.buildWithScope(layer, scope).pipe(
        Effect.asVoid,
        Effect.tapCause((cause) =>
          Cause.hasInterruptsOnly(cause) ? Effect.void : Effect.logWarning(label, { cause }),
        ),
        Effect.forkIn(scope),
      );
    }),
  );
}
