// @vitest-environment jsdom
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

type AtomListener = (result: AsyncResult.AsyncResult<unknown, unknown>) => void;
type CommandSpec = {
  readonly label: string;
  readonly execute: (input: Record<string, never>) => Effect.Effect<unknown, unknown, unknown>;
};

const reactiveAtom = () => ({ id: ++mocks.atomCounter });

const mocks = vi.hoisted(() => ({
  listeners: new Map<unknown, Set<AtomListener>>(),
  values: new Map<unknown, AsyncResult.AsyncResult<unknown, unknown>>(),
  atomsByEnv: new Map<string, { readonly id: number }>(),
  atomCounter: 0,
  runtime: {} as { atom?: (() => { readonly id: number }) | undefined },
  commandSpecs: new Map<string, unknown>(),
  readCaps: undefined as unknown as (request: {
    readonly environmentId: unknown;
    readonly input: Record<string, never>;
  }) => Promise<AsyncResult.AsyncResult<unknown, unknown>>,
  reset() {
    this.listeners.clear();
    this.values.clear();
    this.atomsByEnv.clear();
    this.atomCounter = 0;
    this.readCaps = async () => AsyncResult.success([]);
  },
  emit(atom: unknown, value: AsyncResult.AsyncResult<unknown, unknown>) {
    this.values.set(atom, value);
    for (const listener of this.listeners.get(atom) ?? []) {
      listener(value);
    }
  },
}));

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: { readonly label: string }) => {
    mocks.commandSpecs.set(spec.label, spec);
    return { label: spec.label };
  },
}));

vi.mock("../connection/runtime", () => ({
  connectionAtomRuntime: mocks.runtime,
}));

vi.mock("./atom-registry", () => ({
  appAtomRegistry: {
    get: (atom: unknown) => mocks.values.get(atom) ?? AsyncResult.initial(),
    subscribe: (atom: unknown, listener: AtomListener) => {
      let set = mocks.listeners.get(atom);
      if (!set) {
        set = new Set();
        mocks.listeners.set(atom, set);
      }
      set.add(listener);
      return () => {
        set.delete(listener);
      };
    },
  },
}));

vi.mock("./use-atom-command", () => ({
  useAtomCommand: () => mocks.readCaps,
}));

import {
  createGoat2PhoneCapabilitiesStream,
  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
  GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP,
  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
  hasGoat2PhoneCapability,
  useGoat2PhoneCapabilities,
  type Goat2PhoneCapabilitiesState,
} from "./goat2PhoneCapabilities";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("useGoat2PhoneCapabilities reactive reconnect refresh (P3-18)", () => {
  beforeEach(() => {
    mocks.reset();
    mocks.runtime.atom = reactiveAtom;
  });

  it("refreshes advertised live-view capabilities reactively across disconnect and reconnect", () => {
    const observed: { value: Goat2PhoneCapabilitiesState | null } = { value: null };
    function Probe() {
      observed.value = useGoat2PhoneCapabilities(EnvironmentId.make("env-reactive"), true);
      return null;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    act(() => {
      root.render(<Probe />);
    });

    const subscribedAtoms = [...mocks.listeners.keys()];
    expect(subscribedAtoms).toHaveLength(1);
    const capsAtom = subscribedAtoms[0];

    // Initial connection: host does not advertise live browser view yet.
    act(() => {
      mocks.emit(
        capsAtom,
        AsyncResult.success({ loaded: true, capabilities: ["computer_use_stop"] }),
      );
    });
    expect(observed.value?.loaded).toBe(true);
    expect(
      hasGoat2PhoneCapability(
        observed.value!.capabilities,
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
      ),
    ).toBe(false);

    // Disconnect clears loaded state.
    act(() => {
      mocks.emit(capsAtom, AsyncResult.success({ loaded: false, capabilities: [] }));
    });
    expect(observed.value).toEqual({ loaded: false, capabilities: [] });

    // Reconnect to updated host enables browser_preview_frames + live_view_control automatically.
    act(() => {
      mocks.emit(
        capsAtom,
        AsyncResult.success({
          loaded: true,
          capabilities: [
            "computer_use_stop",
            GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
            GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
          ],
        }),
      );
    });
    expect(observed.value?.loaded).toBe(true);
    expect(
      hasGoat2PhoneCapability(
        observed.value!.capabilities,
        GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
      ),
    ).toBe(true);
    expect(
      hasGoat2PhoneCapability(
        observed.value!.capabilities,
        GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
      ),
    ).toBe(true);

    act(() => root.unmount());
  });

  it("refreshes capabilities from a real SubscriptionRef session stream across disconnect and reconnect", async () => {
    const collected = await Effect.runPromise(
      Effect.gen(function* () {
        const sessionRef = yield* SubscriptionRef.make<Option.Option<{ readonly client: unknown }>>(
          Option.none(),
        );
        const emitted: Goat2PhoneCapabilitiesState[] = [];
        let notifyNext: (() => void) | null = null;
        const waitForCount = (expected: number) =>
          Effect.callback<void>((resume) => {
            if (emitted.length >= expected) {
              resume(Effect.void);
              return;
            }
            notifyNext = () => {
              if (emitted.length >= expected) {
                notifyNext = null;
                resume(Effect.void);
              }
            };
          });

        const fiber = yield* createGoat2PhoneCapabilitiesStream(sessionRef).pipe(
          Stream.tap((value) =>
            Effect.sync(() => {
              emitted.push(value);
              notifyNext?.();
            }),
          ),
          Stream.take(4),
          Stream.runCollect,
          Effect.forkChild,
        );

        yield* waitForCount(1);
        yield* SubscriptionRef.set(
          sessionRef,
          Option.some({
            client: {
              "goat2.phoneCapabilities": () => Effect.succeed(["computer_use_stop"]),
            },
          }),
        );
        yield* waitForCount(2);
        yield* SubscriptionRef.set(sessionRef, Option.none());
        yield* waitForCount(3);
        yield* SubscriptionRef.set(
          sessionRef,
          Option.some({
            client: {
              "goat2.phoneCapabilities": () =>
                Effect.succeed([
                  "computer_use_stop",
                  GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
                  GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
                ]),
            },
          }),
        );
        return yield* Fiber.join(fiber);
      }),
    );

    expect([...collected]).toEqual([
      { loaded: false, capabilities: [] },
      { loaded: true, capabilities: ["computer_use_stop"] },
      { loaded: false, capabilities: [] },
      {
        loaded: true,
        capabilities: [
          "computer_use_stop",
          GOAT2_PHONE_CAPABILITY_BROWSER_PREVIEW_FRAMES,
          GOAT2_PHONE_CAPABILITY_LIVE_VIEW_CONTROL,
        ],
      },
    ]);
  });
});

type SessionRef = SubscriptionRef.SubscriptionRef<Option.Option<{ readonly client: unknown }>>;

const readCommandSpec = () => mocks.commandSpecs.get("read phone capabilities") as CommandSpec;

/** Runs the real read command against a supervisor whose session the test controls. */
const readThroughCommand = (sessionRef: SessionRef) => async () => {
  const value = await Effect.runPromise(
    readCommandSpec()
      .execute({})
      .pipe(
        Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, {
          session: sessionRef,
        } as never),
      ) as Effect.Effect<unknown>,
  );
  return AsyncResult.success(value);
};

const connectedClient = (capabilities: ReadonlyArray<string>) => ({
  client: { "goat2.phoneCapabilities": () => Effect.succeed(capabilities) },
});

describe("useGoat2PhoneCapabilities before the session exists (non-reactive read)", () => {
  beforeEach(() => {
    mocks.reset();
    mocks.runtime.atom = undefined;
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("reports a missing session distinctly from a host with no capabilities", async () => {
    const sessionRef = Effect.runSync(
      SubscriptionRef.make<Option.Option<{ readonly client: unknown }>>(Option.none()),
    );
    const read = readThroughCommand(sessionRef);
    const before = await read();
    expect(AsyncResult.isSuccess(before) ? before.value : "failed").toBeNull();
    Effect.runSync(SubscriptionRef.set(sessionRef, Option.some(connectedClient([]))));
    const after = await read();
    expect(AsyncResult.isSuccess(after) ? after.value : "failed").toEqual([]);
  });

  it("stays unloaded until the session connects, then loads computer_use_stop", async () => {
    const sessionRef = Effect.runSync(
      SubscriptionRef.make<Option.Option<{ readonly client: unknown }>>(Option.none()),
    );
    mocks.readCaps = readThroughCommand(sessionRef);
    const observed: { value: Goat2PhoneCapabilitiesState | null } = { value: null };
    function Probe() {
      observed.value = useGoat2PhoneCapabilities(EnvironmentId.make("env-fallback"), true);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => {
      root.render(<Probe />);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(observed.value).toEqual({ loaded: false, capabilities: [] });

    Effect.runSync(
      SubscriptionRef.set(sessionRef, Option.some(connectedClient(["computer_use_stop"]))),
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(observed.value?.loaded).toBe(true);
    expect(
      hasGoat2PhoneCapability(observed.value!.capabilities, GOAT2_PHONE_CAPABILITY_COMPUTER_USE_STOP),
    ).toBe(true);

    act(() => root.unmount());
  });

  it("stops looking for a session once the screen unmounts with a read in flight", async () => {
    let calls = 0;
    let answer: ((result: AsyncResult.AsyncResult<unknown, unknown>) => void) | undefined;
    mocks.readCaps = () => {
      calls += 1;
      return new Promise((resolve) => {
        answer = resolve;
      });
    };
    function Probe() {
      useGoat2PhoneCapabilities(EnvironmentId.make("env-unmounted"), true);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => {
      root.render(<Probe />);
    });
    expect(calls).toBe(1);
    act(() => root.unmount());
    // The in-flight read answers "no session" only after the screen is gone.
    await act(async () => {
      answer?.(AsyncResult.success(null));
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(calls).toBe(1);
  });
});

