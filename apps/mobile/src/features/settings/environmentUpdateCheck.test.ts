import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Result from "effect/Result";
import { TestClock } from "effect/testing";
import { vi } from "vite-plus/test";

vi.mock("../../connection/runtime", () => ({ connectionAtomRuntime: {} }));
vi.mock("@goat2/client-runtime/state/runtime", () => ({ createEnvironmentCommand: () => ({}) }));

import { readServerUpdate, SERVER_UPDATE_UNKNOWN_MESSAGE } from "./environmentUpdateCheck";

const client = (answer: Effect.Effect<unknown, unknown>) => {
  const calls: unknown[] = [];
  return {
    calls,
    client: {
      "goat2.serverUpdateCheck": (payload?: unknown) => {
        calls.push(payload);
        return answer;
      },
    },
  };
};

it.effect("asks the connected host and offers the release it would install", () =>
  Effect.gen(function* () {
    const host = client(Effect.succeed({ supported: true, currentVersion: "1.0.0", availableVersion: "1.1.0" }));
    expect(yield* readServerUpdate(host.client)).toBe("1.1.0");
    expect(host.calls).toEqual([undefined]);
  }),
);

it.effect("a current host offers nothing", () =>
  Effect.gen(function* () {
    const host = client(Effect.succeed({ supported: true, currentVersion: "1.1.0", availableVersion: null }));
    expect(yield* readServerUpdate(host.client)).toBeNull();
  }),
);

it.effect("a host that cannot answer is reported as unknown, never guessed", () =>
  Effect.gen(function* () {
    for (const host of [client(Effect.succeed({ supported: false })), { client: {} }]) {
      const result = yield* readServerUpdate(host.client).pipe(Effect.result);
      expect(Result.isFailure(result)).toBe(true);
      if (Result.isFailure(result)) expect(result.failure.message).toBe(SERVER_UPDATE_UNKNOWN_MESSAGE);
    }
  }),
);

it.effect("a hung host check ends with an explicit timeout", () =>
  Effect.gen(function* () {
    const lookup = yield* readServerUpdate(client(Effect.never).client).pipe(Effect.result, Effect.forkChild);
    yield* TestClock.adjust("20 seconds");
    const result = yield* Fiber.join(lookup);
    expect(Result.isFailure(result)).toBe(true);
    if (Result.isFailure(result)) expect(result.failure.message).toBe("Checking for updates timed out. Try again.");
  }),
);
