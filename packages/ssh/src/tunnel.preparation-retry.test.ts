import { assert, describe, it } from "@effect/vitest";
import * as Duration from "effect/Duration";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";

import { remoteDeadlineSettleMs } from "./remoteDeadline.ts";
import {
  makeSshPreparationAdmission,
  SshPreparationAdmission,
  SshPreparationOverloadError,
} from "./preparationAdmission.ts";
import { REMOTE_ARCHIVE_LAUNCH_TIMEOUT_MS } from "./remoteRuntime.ts";
import * as SshTunnel from "./tunnel.ts";
import { uploadTarget } from "./tunnel.fixture.ts";
import { fixture, stopped, successfulStatus } from "./tunnel.runtime-status.fixture.ts";

describe("SSH preparation retry", () => {
  it.effect.each(["disconnect", "forget"] as const)(
    "%s cancels a retry scheduled before alias resolution",
    (action) => {
      const f = fixture({ ...stopped, ready: true });
      const underlying = makeSshPreparationAdmission(1);
      let rejected = false;
      let attempts = 0;
      const admission: typeof underlying = {
        ...underlying,
        admit: (key, effect) => {
          attempts++;
          return rejected
            ? underlying.admit(key, effect)
            : Effect.suspend(() => {
                rejected = true;
                return Effect.fail(new SshPreparationOverloadError());
              });
        },
      };
      const target = { alias: "devbox", hostname: "devbox", username: null, port: null };
      return Effect.gen(function* () {
        const manager = yield* SshTunnel.SshEnvironmentManager;
        assert.isTrue(Exit.isFailure(yield* Effect.exit(manager.ensureEnvironment(target))));
        if (action === "disconnect") yield* manager.disconnectEnvironment(target);
        else yield* manager.forgetEnvironment(target, { stopRuntime: "no" });
        yield* TestClock.adjust("2 seconds");
        assert.equal(attempts, 1);
        assert.equal(f.calls.launches, 0);
        assert.equal(f.calls.probes, 0);
      }).pipe(
        Effect.provide(f.layer),
        Effect.provideService(SshPreparationAdmission, admission),
        Effect.scoped,
      );
    },
  );
  it.effect("retries an overload during target resolution", () => {
    const f = fixture({ ...stopped, ready: true });
    const underlying = makeSshPreparationAdmission(1);
    let rejected = false;
    const admission: typeof underlying = {
      ...underlying,
      admit: (key, effect) =>
        rejected
          ? underlying.admit(key, effect)
          : Effect.suspend(() => {
              rejected = true;
              return Effect.fail(new SshPreparationOverloadError());
            }),
    };
    return Effect.gen(function* () {
      const manager = yield* SshTunnel.SshEnvironmentManager;
      const initial = yield* Effect.exit(manager.ensureEnvironment(uploadTarget));
      assert.isTrue(Exit.isFailure(initial));
      yield* TestClock.adjust("2 seconds");
      yield* f.launchStarted(1);
      assert.equal(f.calls.launches, 1);
    }).pipe(
      Effect.provide(f.layer),
      Effect.provideService(SshPreparationAdmission, admission),
      Effect.scoped,
    );
  });
  it.effect("deferred replacement waits for a background preparation permit", () => {
    const f = fixture({ ...stopped, ready: true });
    f.setDrainPending();
    const admission = makeSshPreparationAdmission(1);
    return Effect.gen(function* () {
      const manager = yield* SshTunnel.SshEnvironmentManager;
      const release = yield* Deferred.make<void>();
      yield* manager.ensureEnvironment(uploadTarget);
      const held = yield* admission
        .admit("other", Deferred.await(release))
        .pipe(Effect.forkChild({ startImmediately: true }));
      yield* TestClock.adjust("11 minutes");
      assert.equal(admission.stats().queuedBackground, 1);
      assert.equal(f.calls.launches, 1);
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(held);
      yield* f.launchStarted(2);
      assert.equal(f.calls.launches, 2);
    }).pipe(
      Effect.provide(f.layer),
      Effect.provideService(SshPreparationAdmission, admission),
      Effect.scoped,
    );
  });
  it.effect(
    "a launch that times out is retried until the host is ready, without a manual retry",
    () => {
      const f = fixture({ ...stopped, ready: true });
      f.failLaunchConnections(1);
      return Effect.gen(function* () {
        const manager = yield* SshTunnel.SshEnvironmentManager;
        const first = yield* Effect.exit(
          manager.ensureEnvironment(uploadTarget, { keyOnly: true }),
        );
        assert.isTrue(Exit.isFailure(first));
        const failed = yield* manager.status(uploadTarget);
        assert.notEqual(failed.status?.state, "preparing");
        const admission = yield* SshPreparationAdmission;
        assert.equal(admission.stats().inFlight, 0);

        // A packet timeout can end a running session, so the retry waits until a launch script
        // it lost must have ended; nobody calls ensure or presses Retry.
        yield* TestClock.adjust(
          Duration.millis(remoteDeadlineSettleMs(REMOTE_ARCHIVE_LAUNCH_TIMEOUT_MS)),
        );
        yield* f.launchStarted(2);
        // Joining the automatic attempt's flight observes its outcome without starting another.
        yield* manager.ensureEnvironment(uploadTarget, { keyOnly: true });
        assert.equal(f.calls.launches, 2);
        // Ready-only callers, such as agent host calls, are admitted again.
        yield* manager.readyEnvironment(uploadTarget);
        assert.notEqual(successfulStatus(yield* manager.status(uploadTarget)).state, "preparing");
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    },
  );
});
