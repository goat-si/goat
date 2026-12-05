import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createEnvironmentCommand } from "@goat/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat/contracts";
import type { BrowserOwnersState } from "@goat/client-runtime/goat2/browser-owners";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { useEffect, useMemo, useRef, useState } from "react";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "./atom-registry";
import { useAtomCommand } from "./use-atom-command";

export const GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP = "computer_use_stop" as const;
export const GOAT2_PHONE_CAPABILITY_HOST_MEMORY = "host_memory" as const;
export const GOAT2_PHONE_CAPABILITY_USAGE_LEDGER = "usage_ledger" as const;

export type Goat2PhoneCapability =
  | typeof GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP
  | typeof GOAT2_PHONE_CAPABILITY_HOST_MEMORY
  | typeof GOAT2_PHONE_CAPABILITY_USAGE_LEDGER;

type DynamicClient = Record<
  string,
  ((payload?: unknown) => Effect.Effect<unknown, unknown>) | undefined
>;

export const readGoat2PhoneCapabilitiesCommand = createEnvironmentCommand(connectionAtomRuntime, {
  label: "read phone capabilities",
  execute: Effect.fn("MobilePhoneCapabilities.read")(function* (
    _input: Record<string, never> = {},
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return [] as ReadonlyArray<string>;
    }
    const client = session.value.client as unknown as DynamicClient;
    const method = client["goat2.phoneCapabilities"];
    if (typeof method !== "function") {
      return [] as ReadonlyArray<string>;
    }
    return yield* method(undefined).pipe(
      Effect.map((value) =>
        Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [],
      ),
      Effect.catch(() => Effect.succeed<ReadonlyArray<string>>([])),
    );
  }),
});

export function hasGoat2PhoneCapability(
  capabilities: ReadonlyArray<string>,
  capability: Goat2PhoneCapability,
): boolean {
  return capabilities.includes(capability);
}

export interface Goat2PhoneCapabilitiesState {
  readonly loaded: boolean;
  readonly capabilities: ReadonlyArray<string>;
}

const EMPTY_CAPABILITIES: ReadonlyArray<string> = [];

/** Reads the connected host's advertised phone capabilities from `phone_hello` (0 wire frames). */
export function useGoat2PhoneCapabilities(
  environmentId: EnvironmentId | null,
  enabled: boolean,
): Goat2PhoneCapabilitiesState {
  const readCaps = useAtomCommand(readGoat2PhoneCapabilitiesCommand, { reportFailure: false });
  const readCapsRef = useRef(readCaps);
  const seqRef = useRef(0);
  const [state, setState] = useState<Goat2PhoneCapabilitiesState>({
    loaded: false,
    capabilities: EMPTY_CAPABILITIES,
  });

  useEffect(() => {
    readCapsRef.current = readCaps;
  });

  useEffect(() => {
    const seq = ++seqRef.current;
    if (environmentId === null || !enabled) {
      setState({ loaded: false, capabilities: EMPTY_CAPABILITIES });
      return;
    }
    setState({ loaded: false, capabilities: EMPTY_CAPABILITIES });
    void readCapsRef
      .current({ environmentId, input: {} })
      .then((result) => {
        if (seqRef.current !== seq) return;
        setState({
          loaded: true,
          capabilities: AsyncResult.isSuccess(result) ? result.value : EMPTY_CAPABILITIES,
        });
      })
      .catch(() => {
        if (seqRef.current !== seq) return;
        setState({ loaded: true, capabilities: EMPTY_CAPABILITIES });
      });
  }, [environmentId, enabled]);

  return state;
}

export interface HostComputerUseControlState {
  readonly emergencyStopped: boolean;
  readonly reason?: string | null;
}

type DynamicStreamClient = Record<
  string,
  (() => Stream.Stream<unknown, unknown>) | undefined
>;

const computerUseStateAtomFamily = Atom.family((environmentId: EnvironmentId) =>
  connectionAtomRuntime.atom(
    Stream.unwrap(
      Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        return registry.runStream(
          environmentId,
          Stream.unwrap(
            Effect.gen(function* () {
              const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
              return SubscriptionRef.changes(supervisor.session).pipe(
                Stream.switchMap((sessionOption) => {
                  if (Option.isNone(sessionOption)) {
                    return Stream.succeed<HostComputerUseControlState | null>(null);
                  }
                  const client = sessionOption.value.client as unknown as DynamicStreamClient;
                  const subscribe = client["goat2.subscribeComputerUseState"];
                  if (typeof subscribe !== "function") {
                    return Stream.succeed<HostComputerUseControlState | null>(null);
                  }
                  return subscribe().pipe(
                    Stream.filter(
                      (
                        frame,
                      ): frame is {
                        readonly emergencyStopped: boolean;
                        readonly reason?: string | null;
                      } =>
                        typeof frame === "object" &&
                        frame !== null &&
                        "emergencyStopped" in frame &&
                        typeof (frame as { emergencyStopped?: unknown }).emergencyStopped ===
                          "boolean",
                    ),
                    Stream.map(
                      (frame): HostComputerUseControlState => ({
                        emergencyStopped: frame.emergencyStopped,
                        ...(frame.reason !== undefined ? { reason: frame.reason } : {}),
                      }),
                    ),
                    Stream.catch(() => Stream.empty),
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

/** Subscribes to unsolicited `computer_use_state` host broadcasts when `computer_use_stop` is enabled. */
export function useHostComputerUseState(
  environmentId: EnvironmentId,
  enabled: boolean,
): HostComputerUseControlState | null {
  const [state, setState] = useState<HostComputerUseControlState | null>(null);

  useEffect(() => {
    if (!enabled || typeof (connectionAtomRuntime as { atom?: unknown })?.atom !== "function") {
      setState(null);
      return;
    }
    const atom = computerUseStateAtomFamily(environmentId);
    const applyResult = (result: AsyncResult.AsyncResult<HostComputerUseControlState | null, unknown>) => {
      if (AsyncResult.isSuccess(result)) {
        setState(result.value);
      }
    };
    applyResult(appAtomRegistry.get(atom));
    return appAtomRegistry.subscribe(atom, applyResult);
  }, [environmentId, enabled]);

  return state;
}

type BrowserOwnerClient = Record<string, ((input: { threadId: string }) => Stream.Stream<BrowserOwnersState, unknown>) | undefined>;

const browserOwnersAtom = (key: string) => {
  const [environmentId, threadId] = key.split("\0") as [EnvironmentId, string];
  return connectionAtomRuntime.atom(Stream.unwrap(Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    return registry.runStream(environmentId, Stream.unwrap(Effect.gen(function* () {
      const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
      return SubscriptionRef.changes(supervisor.session).pipe(Stream.switchMap((session) => {
        if (Option.isNone(session)) return Stream.succeed<BrowserOwnersState | null>(null);
        const method = (session.value.client as unknown as BrowserOwnerClient)["goat2.subscribeBrowserOwners"];
        if (!method) return Stream.succeed<BrowserOwnersState | null>(null);
        return method({ threadId }).pipe(Stream.catch(() => Stream.succeed(null)));
      }));
    })));
  })));
};

/** Ephemeral owner evidence is scoped to this connection and thread, and is discarded on loss. */
export function useGoat2BrowserOwners(environmentId: EnvironmentId, threadId: string, enabled: boolean): BrowserOwnersState | null {
  const key = `${environmentId}\0${threadId}`;
  const atom = useMemo(() => browserOwnersAtom(key), [key, enabled]);
  const [current, setCurrent] = useState<{ atom: typeof atom; value: BrowserOwnersState | null } | null>(null);
  useEffect(() => {
    if (!enabled) return;
    let active = true;
    const apply = (result: AsyncResult.AsyncResult<BrowserOwnersState | null, unknown>) => {
      if (active) setCurrent({ atom, value: AsyncResult.isSuccess(result) ? result.value : null });
    };
    apply(appAtomRegistry.get(atom));
    const unsubscribe = appAtomRegistry.subscribe(atom, apply);
    return () => { active = false; unsubscribe(); };
  }, [key, enabled, atom]);
  return enabled && current?.atom === atom ? current.value : null;
}
