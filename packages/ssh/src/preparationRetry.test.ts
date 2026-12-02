import { assert, describe, it } from "@effect/vitest";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Scope from "effect/Scope";
import * as TestClock from "effect/testing/TestClock";

import { SshCommandError } from "./errors.ts";
import { SshPreparationOverloadError } from "./preparationAdmission.ts";
import {
  isTransientPreparationFailure,
  makePreparationRetries,
  preparationRetryDelayMs,
} from "./preparationRetry.ts";
import { uploadTarget } from "./tunnel.fixture.ts";

const sshFailure = (exitCode: number | null, stderr: string) =>
  new SshCommandError({ message: stderr, command: ["ssh"], exitCode, stderr });
const timedOut = sshFailure(null, "Checking GOAT runtime on devbox timed out after 60s.");
const denied = sshFailure(255, "alex@devbox.example.com: Permission denied (publickey).");

describe("SSH preparation retry policy", () => {
  it("retries temporary admission overload", () => {
    assert.isTrue(isTransientPreparationFailure(new SshPreparationOverloadError()));
  });
  it("retries timeouts and dropped connections, never authentication or remote script failures", () => {
    assert.isTrue(isTransientPreparationFailure(timedOut));
    assert.isTrue(
      isTransientPreparationFailure(sshFailure(255, "Connection reset by 10.0.0.2 port 22")),
    );
    assert.isFalse(isTransientPreparationFailure(denied));
    assert.isFalse(isTransientPreparationFailure(sshFailure(1, "unsupported platform")));
  });

  it("backs off exponentially with jitter up to a ten-minute cap", () => {
    assert.equal(preparationRetryDelayMs(0, 0), 1_000);
    assert.equal(preparationRetryDelayMs(0, 1), 2_000);
    assert.equal(preparationRetryDelayMs(1, 1), 4_000);
    assert.equal(preparationRetryDelayMs(10, 1), 600_000);
    assert.equal(preparationRetryDelayMs(10, 0), 300_000);
  });

  it.effect("reduces repeated unreachable attempts and resets after success", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      let attempts = 0;
      let succeeds = false;
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () =>
          Effect.suspend(() => {
            attempts++;
            return succeeds ? Effect.void : Effect.fail(timedOut);
          }),
      });
      yield* retries.failed("devbox", 1, timedOut, uploadTarget);
      yield* TestClock.adjust("1 hour");
      assert.isBelow(attempts, 30);
      succeeds = true;
      yield* TestClock.adjust("10 minutes");
      assert.isUndefined(retries.refusal("devbox", "devbox"));
      const previous = attempts;
      yield* retries.failed("devbox", 1, timedOut, uploadTarget);
      yield* TestClock.adjust("2 seconds");
      assert.equal(attempts, previous + 1);
      yield* Scope.close(scope, Exit.void);
    }),
  );

  it.effect(
    "keeps retrying transient failures and stops on success, a lasting failure, or cancel",
    () =>
      Effect.gen(function* () {
        const scope = yield* Scope.make();
        let wanted = true;
        let attempts = 0;
        const outcomes: Array<Effect.Effect<void, SshCommandError>> = [];
        const retries = makePreparationRetries({
          scope,
          wanted: () => wanted,
          attempt: () =>
            Effect.suspend(() => {
              attempts++;
              return outcomes.shift() ?? Effect.void;
            }),
        });

        // Two more timeouts, then success: three attempts in all, then the loop ends.
        outcomes.push(Effect.fail(timedOut), Effect.fail(timedOut));
        yield* retries.failed("devbox", 1, timedOut, uploadTarget);
        yield* TestClock.adjust("10 minutes");
        assert.equal(attempts, 3);
        assert.isUndefined(retries.refusal("devbox", "devbox"));

        // A failure a person must fix ends the loop.
        outcomes.push(Effect.fail(denied));
        yield* retries.failed("devbox", 1, timedOut, uploadTarget);
        assert.isDefined(retries.refusal("devbox", "devbox"));
        yield* TestClock.adjust("10 minutes");
        assert.equal(attempts, 4);
        assert.isUndefined(retries.refusal("devbox", "devbox"));

        // Nothing loops after a non-transient failure from a caller.
        yield* retries.failed("devbox", 1, denied, uploadTarget);
        yield* TestClock.adjust("10 minutes");
        assert.equal(attempts, 4);

        // Removing the host cancels a pending retry.
        yield* retries.failed("devbox", 1, timedOut, uploadTarget);
        yield* retries.cancel("devbox");
        yield* TestClock.adjust("10 minutes");
        assert.equal(attempts, 4);

        // A host that is no longer wanted is not attempted when the delay ends.
        yield* retries.failed("devbox", 1, timedOut, uploadTarget);
        wanted = false;
        yield* TestClock.adjust("10 minutes");
        assert.equal(attempts, 4);
        yield* Scope.close(scope, Exit.void);
      }),
  );
  it.effect("waits out a lost script's remote deadline before each retry", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      let attempts = 0;
      const lingering = new SshCommandError({
        message: "Connection reset by 10.0.0.2 port 22",
        command: ["ssh"],
        exitCode: 255,
        stderr: "Connection reset by 10.0.0.2 port 22",
        remoteSettleMs: 87_000,
      });
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () =>
          Effect.suspend(() => {
            attempts++;
            return attempts === 1 ? Effect.fail(lingering) : Effect.void;
          }),
      });
      yield* retries.failed("devbox", 1, lingering, uploadTarget);
      // Until its watchdog hangs it up, the old script can hold the host's replacement lock.
      yield* TestClock.adjust("86 seconds");
      assert.equal(attempts, 0);
      yield* TestClock.adjust("1 second");
      assert.equal(attempts, 1);
      // That retry lost its connection the same way, so the next one waits again.
      yield* TestClock.adjust("86 seconds");
      assert.equal(attempts, 1);
      yield* TestClock.adjust("1 second");
      assert.equal(attempts, 2);
      yield* Scope.close(scope, Exit.void);
    }),
  );
  it.effect("never starts another attempt after one was interrupted", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      let attempts = 0;
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () =>
          Effect.suspend(() => {
            attempts++;
            return Effect.interrupt;
          }),
      });
      yield* retries.failed("devbox", 1, timedOut, uploadTarget);
      yield* TestClock.adjust("2 seconds");
      assert.equal(attempts, 1);
      // An interrupted request carries no typed failure to retry.
      yield* TestClock.adjust("10 minutes");
      assert.equal(attempts, 1);
      yield* Scope.close(scope, Exit.void);
    }),
  );
  it.effect("a superseded failure cannot cancel a newer retry", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      let attempts = 0;
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () => Effect.sync(() => attempts++),
      });
      yield* retries.failed("devbox", 1, timedOut, uploadTarget);
      yield* retries.failed("devbox", 1, denied, uploadTarget, () => false);
      assert.isDefined(retries.refusal("devbox", "devbox"));
      yield* TestClock.adjust("2 seconds");
      assert.equal(attempts, 1);
      yield* Scope.close(scope, Exit.void);
    }),
  );
  it.effect("a superseded disconnect cannot cancel a newer retry", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      let attempts = 0;
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () => Effect.sync(() => attempts++),
      });
      yield* retries.failed("devbox", 1, timedOut, uploadTarget);
      yield* retries.cancel("devbox", () => false);
      assert.isDefined(retries.refusal("devbox", "devbox"));
      yield* TestClock.adjust("2 seconds");
      assert.equal(attempts, 1);
      yield* Scope.close(scope, Exit.void);
    }),
  );
  it.effect("disconnect during retry replacement prevents the old request scheduling again", () =>
    Effect.gen(function* () {
      const scope = yield* Scope.make();
      const entered = yield* Deferred.make<void>();
      const interrupting = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      let attempts = 0;
      let stillWanted = true;
      const retries = makePreparationRetries({
        scope,
        wanted: () => true,
        attempt: () =>
          Effect.sync(() => attempts++).pipe(
            Effect.andThen(Deferred.succeed(entered, undefined)),
            Effect.andThen(Effect.never),
            Effect.ensuring(
              Deferred.succeed(interrupting, undefined).pipe(
                Effect.andThen(Deferred.await(release)),
              ),
            ),
          ),
      });
      yield* retries.failed("devbox", undefined, timedOut, uploadTarget);
      const clock = yield* Effect.forkChild(TestClock.adjust("2 seconds"));
      yield* Deferred.await(entered);
      const replacement = yield* Effect.forkChild(
        retries.failed("devbox", undefined, timedOut, uploadTarget, () => stillWanted),
      );
      yield* Deferred.await(interrupting);
      stillWanted = false;
      yield* retries.cancel("devbox");
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(replacement);
      yield* Fiber.join(clock);
      assert.isUndefined(retries.refusal("devbox", "devbox"));
      yield* TestClock.adjust("10 minutes");
      assert.equal(attempts, 1);
      yield* Scope.close(scope, Exit.void);
    }),
  );
});
