// @vitest-environment jsdom
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import React, { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  execute: null as
    | null
    | ((
        input: Record<string, never>,
      ) => Effect.Effect<unknown, unknown, EnvironmentSupervisor.EnvironmentSupervisor>),
  read: vi.fn(),
}));

vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: { execute: typeof harness.execute }) => {
    harness.execute = spec.execute;
    return { label: "read host routine crud" };
  },
  runAtomCommand: (...args: unknown[]) => harness.read(...args),
}));
vi.mock("./atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../connection/runtime", () => ({ connectionAtomRuntime: {} }));

import {
  createHostRoutineCrudStream,
  readHostRoutineCrudCommand,
  useHostRoutineCrud,
} from "./hostRoutineCrud";

const ENV_ID = EnvironmentId.make("mac-studio-1");
const roots: Root[] = [];

async function read(client: unknown) {
  if (harness.execute === null) throw new Error("command execute was not captured");
  const session = Effect.runSync(
    SubscriptionRef.make(Option.some({ client }) as Option.Option<{ readonly client: unknown }>),
  );
  return Effect.runPromise(
    harness
      .execute({})
      .pipe(
        Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, { session } as never),
      ),
  );
}

describe("host routine CRUD capability", () => {
  beforeEach(() => harness.read.mockReset());
  afterEach(() => {
    for (const root of roots.splice(0)) act(() => root.unmount());
    document.body.innerHTML = "";
  });

  it.each([true, false, null])("reads the dynamic client result %s", async (capability) => {
    await expect(
      read({ "goat2.mobileRoutineCrud": () => Effect.succeed(capability) }),
    ).resolves.toBe(capability);
  });

  it("keeps older hosts and malformed or failed reads unknown", async () => {
    await expect(read({})).resolves.toBeNull();
    await expect(
      read({ "goat2.mobileRoutineCrud": () => Effect.succeed("yes") }),
    ).resolves.toBeNull();
    await expect(
      read({ "goat2.mobileRoutineCrud": () => Effect.fail(new Error("closed")) }),
    ).resolves.toBeNull();
  });

  it("follows host status changes without a remount", async () => {
    const values = await Effect.runPromise(
      Effect.gen(function* () {
        let capability = true;
        const client = {
          "goat2.mobileRoutineCrud": () => Effect.sync(() => capability),
        };
        const session = yield* SubscriptionRef.make<Option.Option<{ readonly client: unknown }>>(
          Option.some({ client }),
        );
        const firstEmitted = yield* Deferred.make<void>();
        const disconnected = yield* Deferred.make<void>();
        const stream = createHostRoutineCrudStream(session).pipe(
          Stream.tap((value) =>
            value === null
              ? Deferred.succeed(disconnected, undefined)
              : Deferred.succeed(firstEmitted, undefined),
          ),
          Stream.take(3),
        );
        const collecting = yield* Effect.forkChild(Stream.runCollect(stream));
        yield* Deferred.await(firstEmitted);
        capability = false;
        yield* SubscriptionRef.set(session, Option.none());
        yield* Deferred.await(disconnected);
        yield* SubscriptionRef.set(session, Option.some({ client }));
        return yield* Fiber.join(collecting);
      }),
    );
    expect(values).toEqual([true, null, false]);
  });

  it("loads the capability per environment through the command", async () => {
    harness.read.mockResolvedValue(AsyncResult.success(true));
    const observed: { value: boolean | null } = { value: null };
    function Probe() {
      observed.value = useHostRoutineCrud(ENV_ID);
      return null;
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    roots.push(root);
    await act(async () => root.render(<Probe />));

    expect(observed.value).toBe(true);
    expect(harness.read).toHaveBeenCalledWith(
      expect.anything(),
      readHostRoutineCrudCommand,
      { environmentId: ENV_ID, input: {} },
      expect.objectContaining({ reportFailure: false }),
    );
  });
});
