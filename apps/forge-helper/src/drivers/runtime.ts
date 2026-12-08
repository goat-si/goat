import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeFileSystem from "@effect/platform-node/NodeFileSystem";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as ManagedRuntime from "effect/ManagedRuntime";
import * as Scope from "effect/Scope";

import type { SourceControlDriverServices } from "../../../../packages/v1/source-control-core/src/server/driver.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { HostRequestContext, hostLayer, httpLayer, type RequestCredential, type SettingsProvider } from "../host/index.ts";
import type { CredentialSnapshot } from "../protocol.ts";

/**
 * The services every v1 driver receives (v1 apps/server/src/sourceControl/builtInDrivers.ts:24-30
 * at 25cd07b7), built once per helper generation. The HttpClient is the helper's same-origin
 * boundary, so a driver that uses the shared client cannot follow a cross-origin redirect.
 */
export interface ProviderRuntime {
  /** Builds a v1 driver once, in a scope that lasts until dispose. */
  build<A>(make: Effect.Effect<A, never, SourceControlDriverServices | Scope.Scope>): Promise<A>;
  /**
   * Runs one admitted operation on its own fiber. The credential is visible only through
   * HostRequestContext on that fiber; aborting the signal interrupts the fiber and its children.
   */
  run<A, E>(
    effect: Effect.Effect<A, E, SourceControlDriverServices | HostRequestContext>,
    options: { readonly signal: AbortSignal; readonly credential?: RequestCredential; readonly noWriteReplay?: boolean },
  ): Promise<A>;
  dispose(): Promise<void>;
}

export function requestCredential(snapshot: CredentialSnapshot, field?: RequestCredential["field"]): RequestCredential {
  return { provider: snapshot.provider, origin: snapshot.origin, value: snapshot.value, ...(field === undefined ? {} : { field }) };
}

export function makeProviderRuntime(settings: SettingsProvider): ProviderRuntime {
  const services = Layer.mergeAll(
    hostLayer(settings),
    SourceControlRateLimit.layer,
    httpLayer(),
    NodeFileSystem.layer,
    NodeCrypto.layerDigest,
  );
  const runtime = ManagedRuntime.make(services);
  const scope = Scope.makeUnsafe();
  return {
    build: (make) => runtime.runPromise(Scope.provide(scope)(make)),
    run: (effect, { signal, credential, noWriteReplay }) => runtime.runPromise(
      Effect.provideService(effect, HostRequestContext, { ...(credential === undefined ? {} : { credential }), ...(noWriteReplay ? { noWriteReplay: true } : {}) }),
      { signal },
    ),
    dispose: async () => {
      await runtime.runPromise(Scope.close(scope, Exit.void));
      await runtime.dispose();
    },
  };
}
