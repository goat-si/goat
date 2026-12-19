import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createEnvironmentCommand, runAtomCommand } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useMemo, useRef, useState } from "react";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "./atom-registry";

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

type Session = Option.Option<{ readonly client: unknown }>;

function readSessionCapability(session: Session): Effect.Effect<boolean | null> {
  if (Option.isNone(session)) return Effect.succeed(null);
  const method = (session.value.client as unknown as DynamicClient)["goat2.mobileRoutineCrud"];
  if (typeof method !== "function") return Effect.succeed(null);
  return method(undefined).pipe(
    Effect.map((value) => (typeof value === "boolean" ? value : null)),
    Effect.catch(() => Effect.succeed(null)),
  );
}

/**
 * The paired host's `host_status.mobileRoutineCrud`. Null means no session, no status yet, or an
 * older host; all three keep the operational-only mobile UI.
 */
export const readHostRoutineCrudCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read host routine crud",
  execute: Effect.fn("MobileHostRoutineCrud.read")(function* (_input: Record<string, never> = {}) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    return yield* readSessionCapability(session);
  }),
});

const routineCrudAtomFamily = Atom.family((environmentId: EnvironmentId) =>
  connectionAtomRuntime.atom(
    Stream.unwrap(
      Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        return registry.followStream(
          environmentId,
          Stream.unwrap(
            Effect.gen(function* () {
              const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
              return createHostRoutineCrudStream(
                supervisor.session as unknown as SubscriptionRef.SubscriptionRef<Session>,
              );
            }),
          ),
        );
      }),
    ),
  ),
);

export function createHostRoutineCrudStream(
  sessionRef: SubscriptionRef.SubscriptionRef<Session>,
): Stream.Stream<boolean | null> {
  return SubscriptionRef.changes(sessionRef).pipe(
    Stream.switchMap((session) => Stream.fromEffect(readSessionCapability(session))),
  );
}

/** Reads each visible environment independently; a missing answer never enables a mutation. */
export function useHostRoutineCrudCapabilities(
  environmentIds: ReadonlyArray<EnvironmentId>,
): ReadonlyMap<EnvironmentId, boolean | null> {
  const key = environmentIds.join("\0");
  const sequence = useRef(0);
  const [snapshot, setSnapshot] = useState<{
    readonly key: string;
    readonly values: ReadonlyMap<EnvironmentId, boolean | null>;
  }>({ key: "", values: new Map() });
  const canSubscribeReactive =
    typeof (connectionAtomRuntime as { atom?: unknown })?.atom === "function" &&
    typeof (appAtomRegistry as { subscribe?: unknown })?.subscribe === "function";

  useEffect(() => {
    const currentSequence = ++sequence.current;
    const ids = key === "" ? [] : (key.split("\0") as EnvironmentId[]);
    let active = true;
    setSnapshot({ key, values: new Map(ids.map((id) => [id, null])) });
    if (canSubscribeReactive) {
      const values = new Map<EnvironmentId, boolean | null>(ids.map((id) => [id, null]));
      const subscriptions = ids.map((environmentId) => {
        const atom = routineCrudAtomFamily(environmentId);
        const apply = (result: AsyncResult.AsyncResult<boolean | null, unknown>) => {
          if (!active || !AsyncResult.isSuccess(result)) return;
          values.set(environmentId, result.value);
          setSnapshot({ key, values: new Map(values) });
        };
        apply(appAtomRegistry.get(atom));
        return appAtomRegistry.subscribe(atom, apply);
      });
      return () => {
        active = false;
        for (const unsubscribe of subscriptions) unsubscribe();
      };
    }
    void Promise.all(
      ids.map(async (environmentId) => {
        const result = await runAtomCommand(
          appAtomRegistry,
          readHostRoutineCrudCommand,
          { environmentId, input: {} },
          { label: "read host routine crud", reportFailure: false },
        ).catch(() => null);
        return [
          environmentId,
          result !== null && AsyncResult.isSuccess(result) && typeof result.value === "boolean"
            ? result.value
            : null,
        ] as const;
      }),
    ).then((entries) => {
      if (!active || sequence.current !== currentSequence) return;
      setSnapshot({ key, values: new Map(entries) });
    });
    return () => {
      active = false;
    };
  }, [key, canSubscribeReactive]);

  return useMemo(() => (snapshot.key === key ? snapshot.values : new Map()), [key, snapshot]);
}

export function useHostRoutineCrud(environmentId: EnvironmentId | null): boolean | null {
  const environmentIds = useMemo(
    () => (environmentId === null ? [] : [environmentId]),
    [environmentId],
  );
  const capabilities = useHostRoutineCrudCapabilities(environmentIds);
  return environmentId === null ? null : (capabilities.get(environmentId) ?? null);
}
