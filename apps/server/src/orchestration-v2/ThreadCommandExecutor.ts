import type { ThreadId } from "@goat/contracts";
import * as KeyedLock from "@goat/shared/KeyedLock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

export class ThreadCommandExecutor extends Context.Service<
  ThreadCommandExecutor,
  KeyedLock.KeyedLock<ThreadId> & {
    readonly withLockIfHeld: <A, E, R>(
      key: ThreadId,
      effect: Effect.Effect<A, E, R>,
    ) => Effect.Effect<A, E, R>;
  }
>()("goat/orchestration-v2/ThreadCommandExecutor") {}

export const layer = Layer.effect(
  ThreadCommandExecutor,
  Effect.gen(function* () {
    const lock = yield* KeyedLock.make<ThreadId>();
    const owners = new Map<ThreadId, number>();
    const withLock: KeyedLock.KeyedLock<ThreadId>["withLock"] = (key, effect) =>
      lock.withLock(
        key,
        Effect.withFiber((fiber) =>
          Effect.acquireUseRelease(
            Effect.sync(() => owners.set(key, fiber.id)),
            () => effect,
            () =>
              Effect.sync(() => {
                owners.delete(key);
              }),
          ),
        ),
      );
    return ThreadCommandExecutor.of({
      activeKeys: lock.activeKeys,
      withLock,
      withLockIfHeld: Effect.fn("ThreadCommandExecutor.withLockIfHeld")((key, effect) =>
        Effect.withFiber((fiber) =>
          owners.get(key) === fiber.id ? effect : withLock(key, effect),
        ),
      ),
    });
  }),
);
