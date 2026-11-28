import { describe, expect, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import { TestClock } from "effect/testing";

import {
  makeSshPreparationAdmission,
  SshPreparationPriority,
  SshPreparationWaitObserver,
} from "./preparationAdmission.ts";

describe("SSH preparation admission", () => {
  it.effect("limits ten preparations to four and releases every permit", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(4);
      const release = yield* Deferred.make<void>();
      const fibers = yield* Effect.forEach(
        Array.from({ length: 10 }, (_, i) => i),
        (i) =>
          admission
            .admit(String(i), Deferred.await(release))
            .pipe(Effect.forkChild({ startImmediately: true })),
      );
      expect(admission.stats()).toEqual({ inFlight: 4, queuedForeground: 6, queuedBackground: 0 });
      yield* Deferred.succeed(release, undefined);
      yield* Effect.forEach(fibers, Fiber.join);
      expect(admission.stats()).toEqual({ inFlight: 0, queuedForeground: 0, queuedBackground: 0 });
    }),
  );

  it.effect("reports the wait and queue counts when a queued request is granted", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const release = yield* Deferred.make<void>();
      const observed: unknown[] = [];
      const held = yield* admission
        .admit("held", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      const waiting = yield* admission.admit("waiting", Effect.void).pipe(
        Effect.provideService(SshPreparationWaitObserver, (waitMs, stats) => {
          observed.push({ waitMs, ...stats });
        }),
        Effect.forkChild({ startImmediately: true }),
      );
      yield* TestClock.adjust("1 second");
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* Fiber.join(waiting);
      expect(observed).toEqual([
        { waitMs: 1000, inFlight: 1, queuedForeground: 0, queuedBackground: 0 },
      ]);
    }),
  );

  it.effect("allows nested acquisition without consuming another permit", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      yield* admission.admit(
        "outer",
        admission.admit(
          "inner",
          Effect.sync(() => {
            expect(admission.stats().inFlight).toBe(1);
          }),
        ),
      );
      expect(admission.stats().inFlight).toBe(0);
    }),
  );

  it.effect("grants a waiting background request after four foreground grants", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const release = yield* Deferred.make<void>();
      const order: string[] = [];
      const first = yield* admission
        .admit("held", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      const background = yield* admission
        .admit(
          "bg",
          Effect.sync(() => {
            order.push("bg");
          }),
        )
        .pipe(
          Effect.provideService(SshPreparationPriority, "background"),
          Effect.forkChild({ startImmediately: true }),
        );
      const foreground = yield* Effect.forEach([1, 2, 3, 4, 5], (i) =>
        admission
          .admit(
            String(i),
            Effect.sync(() => {
              order.push(String(i));
            }),
          )
          .pipe(Effect.forkChild({ startImmediately: true })),
      );
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(first);
      yield* Effect.forEach(foreground, Fiber.join);
      yield* Fiber.join(background);
      expect(order).toEqual(["1", "2", "3", "4", "bg", "5"]);
    }),
  );

  it.effect("removes interrupted waiters and releases permits after failure", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const release = yield* Deferred.make<void>();
      const held = yield* admission
        .admit("held", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      const waiting = yield* admission
        .admit("waiting", Effect.void)
        .pipe(Effect.forkChild({ startImmediately: true }));
      yield* Fiber.interrupt(waiting);
      expect(admission.stats().queuedForeground).toBe(0);
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* Effect.flip(admission.admit("failure", Effect.fail("failure")));
      yield* admission.admit("next", Effect.void);
      expect(admission.stats().inFlight).toBe(0);
    }),
  );

  it.effect("releases a permit when its running preparation is interrupted", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const entered = yield* Deferred.make<void>();
      const running = yield* admission
        .admit("running", Deferred.succeed(entered, undefined).pipe(Effect.andThen(Effect.never)))
        .pipe(Effect.forkChild({ startImmediately: true }));
      yield* Deferred.await(entered);
      yield* Fiber.interrupt(running);
      yield* admission.admit("next", Effect.void);
      expect(admission.stats().inFlight).toBe(0);
    }),
  );

  it.effect("preserves an uninterruptible caller while it waits for admission", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const release = yield* Deferred.make<void>();
      const entered = yield* Deferred.make<void>();
      const held = yield* admission
        .admit("held", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      const waiting = yield* admission
        .admit("waiting", Deferred.succeed(entered, undefined))
        .pipe(Effect.uninterruptible, Effect.forkChild({ startImmediately: true }));
      const interrupt = yield* Fiber.interrupt(waiting).pipe(
        Effect.forkChild({ startImmediately: true }),
      );
      expect(admission.stats().queuedForeground).toBe(1);
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* Fiber.join(interrupt);
      expect(yield* Deferred.isDone(entered)).toBe(true);
      expect(admission.stats().inFlight).toBe(0);
    }),
  );

  it.effect("does not reuse an inherited lease after its owner releases", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const continueChild = yield* Deferred.make<void>();
      const childStarted = yield* Deferred.make<void>();
      const child = yield* admission.admit(
        "parent",
        Deferred.await(continueChild).pipe(
          Effect.andThen(admission.admit("child", Deferred.succeed(childStarted, undefined))),
          Effect.forkDetach({ startImmediately: true }),
        ),
      );
      const release = yield* Deferred.make<void>();
      const held = yield* admission
        .admit("other", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      yield* Deferred.succeed(continueChild, undefined);
      expect(admission.stats().queuedForeground).toBe(1);
      expect(yield* Deferred.isDone(childStarted)).toBe(false);
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* Fiber.join(child);
      expect(yield* Deferred.isDone(childStarted)).toBe(true);
    }),
  );

  it.effect("rejects requests beyond the queue bound with an SSH error", () =>
    Effect.gen(function* () {
      const admission = makeSshPreparationAdmission(1);
      const release = yield* Deferred.make<void>();
      const held = yield* admission
        .admit("held", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      const waiting = yield* Effect.forEach(
        Array.from({ length: 1024 }, (_, i) => i),
        (i) =>
          admission
            .admit(String(i), Effect.void)
            .pipe(Effect.forkChild({ startImmediately: true })),
      );
      const error = yield* Effect.flip(admission.admit("overflow", Effect.void));
      expect(error._tag).toBe("SshLaunchError");
      expect(error.message).toContain("queue is full");
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* Effect.forEach(waiting, Fiber.join);
      expect(admission.stats().inFlight).toBe(0);
    }),
  );
});
