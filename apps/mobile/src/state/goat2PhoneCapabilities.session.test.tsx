// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import type * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

/**
 * The capability atoms run on a real atom runtime and registry here. Only the environment
 * registry is a stand-in, with the real one's contract: runStream fails while the environment
 * is not registered, and followStream waits for it and follows a replaced supervisor.
 */
type SessionValue = Option.Option<{ readonly client: unknown }>;
type SessionRef = SubscriptionRef.SubscriptionRef<SessionValue>;

const harness = vi.hoisted(() => ({
  entries: new Map<string, unknown>(),
}));

vi.mock("../connection/runtime", async () => {
  const { EnvironmentRegistry } = await import("@goat2/client-runtime/connection");
  const { Atom } = await import("effect/reactivity");
  const Layer = await import("effect/Layer");
  const Streams = await import("effect/Stream");
  const Effect = await import("effect/Effect");
  const Option = await import("effect/Option");
  const SubscriptionRef = await import("effect/SubscriptionRef");
  const { EnvironmentSupervisor } = await import("@goat2/client-runtime/connection");
  type Entry = SubscriptionRef.SubscriptionRef<Option.Option<{ readonly session: unknown }>>;
  const entryFor = (environmentId: string): Entry => {
    let entry = harness.entries.get(environmentId) as Entry | undefined;
    if (!entry) {
      entry = Effect.runSync(SubscriptionRef.make(Option.none()));
      harness.entries.set(environmentId, entry);
    }
    return entry;
  };
  const provide = <A, E, R>(stream: Stream.Stream<A, E, R>, supervisor: unknown) =>
    Streams.provideService(stream, EnvironmentSupervisor.EnvironmentSupervisor, supervisor as never);
  const registry = {
    runStream: <A, E, R>(environmentId: string, stream: Stream.Stream<A, E, R>) =>
      Streams.unwrap(
        SubscriptionRef.get(entryFor(environmentId)).pipe(
          Effect.flatMap((current) =>
            Option.isNone(current)
              ? Effect.fail(
                  new EnvironmentRegistry.EnvironmentNotRegisteredError({
                    environmentId: environmentId as never,
                  }),
                )
              : Effect.succeed(provide(stream, current.value)),
          ),
        ),
      ),
    followStream: <A, E, R>(environmentId: string, stream: Stream.Stream<A, E, R>) =>
      SubscriptionRef.changes(entryFor(environmentId)).pipe(
        Streams.switchMap((current) =>
          Option.isNone(current) ? Streams.empty : provide(stream, current.value),
        ),
      ),
  };
  return {
    connectionAtomRuntime: Atom.runtime(
      Layer.succeed(EnvironmentRegistry.EnvironmentRegistry, registry as never),
    ),
  };
});

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: { readonly label: string }) => ({
    label: spec.label,
  }),
}));
vi.mock("./use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: { children?: ReactNode; testID?: string; onPress?: () => void }) => (
    <button type="button" data-testid={props.testID} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../i18n/safeGT", () => ({ useSafeGT: () => (source: string) => source }));

import { MobileComputerUseEmergencyStop } from "../features/threads/MobileComputerUseEmergencyStop";
import {
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
  type Goat2PhoneCapabilitiesState,
} from "./goat2PhoneCapabilities";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const settle = () =>
  act(async () => {
    for (let i = 0; i < 5; i++) await new Promise((resolve) => setTimeout(resolve, 5));
  });

const register = (environmentId: string, sessionRef: SessionRef) =>
  Effect.runSync(
    SubscriptionRef.set(
      harness.entries.get(environmentId) as SubscriptionRef.SubscriptionRef<
        Option.Option<{ readonly session: unknown }>
      >,
      Option.some({ session: sessionRef }),
    ),
  );

const connect = (sessionRef: SessionRef, capabilities: ReadonlyArray<string>) =>
  Effect.runSync(
    SubscriptionRef.set(
      sessionRef,
      Option.some({
        client: { "goat2.phoneCapabilities": () => Effect.succeed(capabilities) },
      }),
    ),
  );

const newSession = () => Effect.runSync(SubscriptionRef.make<SessionValue>(Option.none()));

describe("useGoat2PhoneCapabilities on the session-following atom", () => {
  beforeEach(() => {
    harness.entries.clear();
  });

  it("stays unloaded until the environment registers and connects, then loads computer_use_stop", async () => {
    const environmentId = "env-registers-late";
    const observed: { value: Goat2PhoneCapabilitiesState | null } = { value: null };
    function Probe() {
      observed.value = useGoat2PhoneCapabilities(EnvironmentId.make(environmentId), true);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => {
      root.render(<Probe />);
    });
    await settle();
    expect(observed.value).toEqual({ loaded: false, capabilities: [] });

    const sessionRef = newSession();
    register(environmentId, sessionRef);
    await settle();
    expect(observed.value).toEqual({ loaded: false, capabilities: [] });

    connect(sessionRef, [GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP]);
    await settle();
    expect(observed.value?.loaded).toBe(true);
    expect(
      hasGoat2PhoneCapability(observed.value!.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP),
    ).toBe(true);

    act(() => root.unmount());
  });

  it("shows the emergency stop once a host that advertises computer_use_stop connects", async () => {
    const environmentId = "env-stop-after-connect";
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <MobileComputerUseEmergencyStop
          environmentId={EnvironmentId.make(environmentId)}
          active
          emergencyStopped={false}
        />,
      );
    });
    await settle();
    expect(host.querySelector('[data-testid="mobile-cua-stop-button"]')).toBeNull();

    const sessionRef = newSession();
    register(environmentId, sessionRef);
    connect(sessionRef, [GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP]);
    await settle();
    expect(host.querySelector('[data-testid="mobile-cua-stop-button"]')).not.toBeNull();

    act(() => root.unmount());
  });
});

