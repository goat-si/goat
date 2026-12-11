import { createHydrationScheduler, setViewedEnvironment } from "@goat2/client-runtime/connection";
import { Persistence } from "@goat2/client-runtime/platform";
import { EnvironmentId, type OrchestrationV2ShellSnapshot } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { loadCachedShellSnapshot } from "./cachedShellLoad";

const env = (index: number) => EnvironmentId.make(`env-${index}`);

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const flush = async () => {
  // discipline-allow: test-fixed-sleep zero-delay macrotask turns; no child process or deadline
  for (let i = 0; i < 10; i += 1) await new Promise<void>((resolve) => setTimeout(resolve, 0));
};

/** A cache store whose reads wait until the test lets each one finish. */
function fakeStore() {
  const started: EnvironmentId[] = [];
  const inFlight = new Set<EnvironmentId>();
  let maxOtherInFlight = 0;
  const gates = new Map<EnvironmentId, ReturnType<typeof deferred>>();
  const store = {
    loadShell: (environmentId: EnvironmentId) =>
      Effect.promise(async () => {
        started.push(environmentId);
        inFlight.add(environmentId);
        const gate = deferred();
        gates.set(environmentId, gate);
        await gate.promise;
        inFlight.delete(environmentId);
        return Option.some({ environmentId } as unknown as OrchestrationV2ShellSnapshot);
      }),
  } as unknown as Persistence.EnvironmentCacheStore["Service"];
  return {
    store,
    started,
    finish: (id: EnvironmentId) => gates.get(id)?.resolve(),
    trackOthers: (viewed: EnvironmentId) => {
      const others = [...inFlight].filter((id) => id !== viewed).length;
      maxOtherInFlight = Math.max(maxOtherInFlight, others);
      return others;
    },
    maxOtherInFlight: () => maxOtherInFlight,
  };
}

afterEach(() => setViewedEnvironment(null));

describe("cached shell decode scheduling", () => {
  it("decodes the viewed machine first and the other machines one at a time", async () => {
    const viewed = env(3);
    setViewedEnvironment(viewed);
    const scheduler = createHydrationScheduler({
      viewedId: () => viewed,
      yieldToHost: () => Promise.resolve(),
      // Far past the test, so the slot is only freed by a finished decode.
      holdLimitMs: 60_000,
    });
    const fake = fakeStore();
    const memo = new Map<EnvironmentId, OrchestrationV2ShellSnapshot>();
    const results = [env(1), env(2), viewed, env(4)].map((id) =>
      Effect.runPromise(
        loadCachedShellSnapshot(id, memo, scheduler).pipe(
          Effect.provideService(Persistence.EnvironmentCacheStore, fake.store),
        ),
      ),
    );
    await flush();
    // The viewed machine started without waiting behind the earlier ones; one other runs.
    expect(fake.started[0]).toBe(viewed);
    expect(fake.started).toHaveLength(2);
    expect(fake.trackOthers(viewed)).toBe(1);

    for (let round = 0; round < 3; round += 1) {
      const running = fake.started.at(-1)!;
      fake.finish(running);
      await flush();
      fake.trackOthers(viewed);
    }
    fake.finish(viewed);
    await flush();

    expect(fake.started).toEqual([viewed, env(1), env(2), env(4)]);
    expect(fake.maxOtherInFlight()).toBe(1);
    const snapshots = await Promise.all(results);
    expect(snapshots.map((snapshot) => (snapshot as unknown as { environmentId: string }).environmentId))
      .toEqual([env(1), env(2), viewed, env(4)]);
    expect([...memo.keys()].sort()).toEqual([env(1), env(2), viewed, env(4)].sort());
  });

  it("keeps the last loaded snapshot when a later read fails", async () => {
    const id = env(7);
    const memo = new Map<EnvironmentId, OrchestrationV2ShellSnapshot>([
      [id, { environmentId: id } as unknown as OrchestrationV2ShellSnapshot],
    ]);
    const scheduler = createHydrationScheduler({
      viewedId: () => id,
      yieldToHost: () => Promise.resolve(),
    });
    const failing = {
      loadShell: () => Effect.fail(new Error("read failed")),
    } as unknown as Persistence.EnvironmentCacheStore["Service"];
    const snapshot = await Effect.runPromise(
      loadCachedShellSnapshot(id, memo, scheduler).pipe(
        Effect.provideService(Persistence.EnvironmentCacheStore, failing),
      ),
    );
    expect(snapshot).toBe(memo.get(id));
  });
});

