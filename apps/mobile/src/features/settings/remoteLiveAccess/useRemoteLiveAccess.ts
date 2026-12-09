import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD } from "@goat/client-runtime/goat2/remote-live-access";
import type { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useState } from "react";

import { connectionAtomRuntime } from "../../../connection/runtime";
import { appAtomRegistry } from "../../../state/atom-registry";
import { remoteLiveAccessFromHost, type MobileRemoteLiveAccess } from "./remoteLiveAccess.logic";

type DynamicStreamClient = Record<string, (() => Stream.Stream<unknown, unknown>) | undefined>;

const LOADING: MobileRemoteLiveAccess = { status: "loading" };
const UNSUPPORTED: MobileRemoteLiveAccess = { status: "unsupported" };
const UNAVAILABLE: MobileRemoteLiveAccess = { status: "unavailable" };

// followStream waits for the environment to register and follows a replaced supervisor; each new session reads the
// host again, so an updated host moves from outdated to supported on reconnect.
const remoteLiveAccessAtomFamily = Atom.family((environmentId: EnvironmentId) =>
  connectionAtomRuntime.atom(
    Stream.unwrap(
      Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        return registry.followStream(
          environmentId,
          Stream.unwrap(
            Effect.gen(function* () {
              const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
              return SubscriptionRef.changes(supervisor.session).pipe(
                Stream.switchMap((sessionOption) => {
                  if (Option.isNone(sessionOption)) return Stream.succeed(LOADING);
                  const client = sessionOption.value.client as unknown as DynamicStreamClient;
                  const subscribe = client[GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD];
                  if (typeof subscribe !== "function") return Stream.succeed(UNSUPPORTED);
                  return subscribe().pipe(
                    Stream.map(remoteLiveAccessFromHost),
                    Stream.catch(() => Stream.succeed(UNAVAILABLE)),
                  );
                }),
              );
            }),
          ),
        );
      }),
    ),
  ),
);

/** The paired host's remote live access, live while mounted; loading until the host answers. */
export function useRemoteLiveAccess(
  environmentId: EnvironmentId,
  enabled: boolean,
): MobileRemoteLiveAccess {
  const [state, setState] = useState<{
    readonly environmentId: EnvironmentId;
    readonly value: MobileRemoteLiveAccess;
  } | null>(null);

  useEffect(() => {
    if (!enabled || typeof (connectionAtomRuntime as { atom?: unknown })?.atom !== "function") return;
    let active = true;
    const atom = remoteLiveAccessAtomFamily(environmentId);
    const apply = (result: AsyncResult.AsyncResult<MobileRemoteLiveAccess, unknown>) => {
      if (!active) return;
      if (AsyncResult.isSuccess(result)) setState({ environmentId, value: result.value });
      else if (AsyncResult.isFailure(result)) setState({ environmentId, value: UNAVAILABLE });
    };
    apply(appAtomRegistry.get(atom));
    const unsubscribe = appAtomRegistry.subscribe(atom, apply);
    return () => {
      active = false;
      unsubscribe();
    };
  }, [environmentId, enabled]);

  return enabled && state?.environmentId === environmentId ? state.value : LOADING;
}
