import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, describe, it } from "@effect/vitest";
import type { DesktopSshPreparationProgress } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Queue from "effect/Queue";
import * as References from "effect/References";
import { TestClock } from "effect/testing";
import { SshHostAnswered, SshReconnectCost } from "./command.ts";
import { SshEnsureSupersededError, SshPreparationTimeoutError } from "./errors.ts";
import type { PreparationAdmission } from "./ensureFlight.ts";
import { makeSshPreparationAdmission, SshPreparationAdmission } from "./preparationAdmission.ts";
import { makeEnsureFlightFixture } from "./tunnel.ensure-flight.fixture.ts";
import { uploadTarget } from "./tunnel.fixture.ts";
import { SshEnvironmentManager } from "./tunnel.ts";

describe("real manager preparation sharing", () => {
  it.effect("pairing retains admission priority over preparation waiting for its target lock", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      f.state.holdUpload = false;
      const underlying = makeSshPreparationAdmission(1);
      const pairingPaused = yield* Deferred.make<void>();
      const releasePairingAdmission = yield* Deferred.make<void>();
      const preparationAdmitted = yield* Deferred.make<void>();
      const leader = yield* Deferred.make<void>();
      let pauseNextAdmission = false;
      let nextEnsureAdmissions = 0;
      let watchingNextEnsure = false;
      const admission: typeof underlying = {
        stats: underlying.stats,
        admit: (key, effect) =>
          Effect.suspend(() => {
            if (pauseNextAdmission) {
              pauseNextAdmission = false;
              return Deferred.succeed(pairingPaused, undefined).pipe(
                Effect.andThen(Deferred.await(releasePairingAdmission)),
                Effect.andThen(underlying.admit(key, effect)),
              );
            }
            const isPreparation = watchingNextEnsure && ++nextEnsureAdmissions === 2;
            return underlying.admit(
              key,
              Effect.suspend(() =>
                isPreparation
                  ? Deferred.succeed(preparationAdmitted, undefined).pipe(Effect.andThen(effect))
                  : effect,
              ),
            );
          }),
      };
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        const initial = yield* manager.ensureEnvironment(uploadTarget);
        if ("type" in initial) return yield* Effect.die("Expected a ready attachment");
        if (initial.attachmentId === undefined)
          return yield* Effect.die("Expected an attachment ID");
        const attachmentId = initial.attachmentId;
        const pairing = yield* manager
          .ensureEnvironment(uploadTarget, {
            preparedAttachmentId: attachmentId,
            issuePairingToken: true,
            onPreparationAdmission: () => {
              pauseNextAdmission = true;
            },
          })
          .pipe(Effect.forkChild({ startImmediately: true }));
        yield* Deferred.await(pairingPaused);
        watchingNextEnsure = true;
        const next = yield* manager
          .ensureEnvironment(uploadTarget, {
            onPreparationAdmission: () => {
              Deferred.doneUnsafe(leader, Exit.void);
            },
          })
          .pipe(Effect.forkChild({ startImmediately: true }));
        yield* Deferred.await(leader);
        yield* TestClock.adjust("1 millis");
        yield* Deferred.succeed(releasePairingAdmission, undefined);
        const first = yield* Effect.race(
          Deferred.await(f.pairingEntered).pipe(Effect.as("pairing")),
          Deferred.await(preparationAdmitted).pipe(Effect.as("preparation")),
        );
        assert.equal(first, "pairing");
        yield* Fiber.join(pairing);
        yield* Fiber.join(next);
      }).pipe(
        Effect.provide(f.layer),
        Effect.provideService(SshPreparationAdmission, admission),
        Effect.scoped,
      );
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );
  it.effect("two managers share the same preparation limit", () =>
    Effect.gen(function* () {
      const first = yield* makeEnsureFlightFixture;
      const second = yield* makeEnsureFlightFixture;
      const admission = yield* SshPreparationAdmission;
      const ensure = (f: typeof first) =>
        Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          return yield* manager.ensureEnvironment(uploadTarget);
        }).pipe(
          Effect.provide(f.layer),
          Effect.scoped,
          Effect.forkChild({ startImmediately: true }),
        );
      const firstFiber = yield* ensure(first);
      yield* Deferred.await(first.uploadEntered);
      const secondFiber = yield* ensure(second);
      assert.isFalse(yield* Deferred.isDone(second.uploadEntered));
      yield* Deferred.succeed(first.releaseUpload, undefined);
      yield* Deferred.await(second.uploadEntered);
      assert.equal(admission.stats().inFlight, 1);
      yield* Deferred.succeed(second.releaseUpload, undefined);
      yield* Fiber.join(firstFiber);
      yield* Fiber.join(secondFiber);
    }).pipe(
      Effect.provideService(SshPreparationAdmission, makeSshPreparationAdmission(1)),
      Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      Effect.scoped,
    ),
  );
  it.effect("keeps the preparation permit after the initiating caller is interrupted", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        const admission = yield* SshPreparationAdmission;
        const caller = yield* manager.ensureEnvironment(uploadTarget).pipe(Effect.forkChild);
        yield* Deferred.await(f.uploadEntered);
        assert.equal(admission.stats().inFlight, 1);
        yield* Fiber.interrupt(caller);
        assert.equal(admission.stats().inFlight, 1);
        yield* Deferred.succeed(f.releaseUpload, undefined);
        yield* manager.ensureEnvironment(uploadTarget);
        assert.equal(admission.stats().inFlight, 0);
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );
  it.effect("equivalent unresolved and explicit targets share one acquisition and tunnel", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        const first = yield* manager
          .ensureEnvironment({ ...uploadTarget, username: null, port: null })
          .pipe(Effect.forkChild);
        yield* Deferred.await(f.uploadEntered);
        const admissions = yield* Queue.unbounded<PreparationAdmission>();
        const second = yield* manager
          .ensureEnvironment(uploadTarget, {
            onPreparationAdmission: (admission) => {
              Queue.offerUnsafe(admissions, admission);
            },
          })
          .pipe(Effect.forkChild);
        assert.equal((yield* Queue.take(admissions)).disposition, "join");
        yield* Deferred.succeed(f.releaseUpload, undefined);
        yield* Fiber.join(first);
        yield* Fiber.join(second);
        assert.equal(f.count.launches, 1);
        assert.equal(f.count.forwards, 1);
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect("disconnect with explicit identity supersedes an unresolved ensure", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        const terminal = yield* Deferred.make<void>();
        const caller = yield* Effect.exit(
          manager.ensureEnvironment(
            { ...uploadTarget, username: null, port: null },
            {
              onPreparationProgress: (p) => {
                if (p.outcome === "superseded") Deferred.doneUnsafe(terminal, Exit.void);
              },
            },
          ),
        ).pipe(Effect.forkChild);
        yield* Deferred.await(f.uploadEntered);
        const disconnect = yield* manager
          .disconnectEnvironment(uploadTarget)
          .pipe(Effect.forkChild);
        yield* Deferred.await(terminal);
        yield* Deferred.succeed(f.releaseUpload, undefined);
        assert.isTrue(Exit.isFailure(yield* Fiber.join(caller)));
        yield* Fiber.join(disconnect);
        assert.equal(f.count.forwards, 0);
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect("returns a savable alias that follows later SSH config port changes", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      f.state.holdUpload = false;
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        f.state.configuredPort = 2222;
        const first = yield* manager.ensureEnvironment({ ...uploadTarget, port: null });
        if ("type" in first) return yield* Effect.die("Expected a ready attachment");
        assert.isNull(first.target.port);
        f.state.configuredPort = 2223;
        const second = yield* manager.ensureEnvironment(first.target);
        if ("type" in second) return yield* Effect.die("Expected a ready attachment");
        assert.isNull(second.target.port);
        assert.deepEqual(f.forwardedPorts, ["2222", "2223"]);
        assert.isTrue(f.state.sharedHomeWait);
        assert.equal(f.count.forwards, 2);
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect(
    "two windows join one 258-second acquisition/upload; leader cancellation leaves independent pairing tokens",
    () =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const admissions = yield* Queue.unbounded<PreparationAdmission>();
          const events: DesktopSshPreparationProgress[][] = [[], [], []];
          const answered = [0, 0, 0];
          const ensure = (window: number) =>
            manager
              .ensureEnvironment(uploadTarget, {
                issuePairingToken: true,
                onPreparationProgress: (progress) => events[window]!.push(progress),
                onPreparationAdmission: (admission) => {
                  Queue.offerUnsafe(admissions, admission);
                },
              })
              .pipe(
                Effect.provideService(SshHostAnswered, () => {
                  answered[window]!++;
                }),
              );
          const leader = yield* ensure(0).pipe(Effect.forkChild);
          assert.equal((yield* Queue.take(admissions)).disposition, "leader");
          yield* Deferred.await(f.uploadEntered);
          yield* TestClock.adjust("20 seconds");
          const second = yield* ensure(1).pipe(Effect.forkChild);
          assert.equal((yield* Queue.take(admissions)).disposition, "join");
          yield* Fiber.interrupt(leader);
          const detached = events[0]!.length;
          yield* TestClock.adjust("40 seconds");
          const third = yield* ensure(2).pipe(Effect.forkChild);
          assert.equal((yield* Queue.take(admissions)).disposition, "join");
          assert.equal(events[2]![0]?.remainingMs, 840_000);
          assert.equal(events[2]![0]?.phase, "uploading");
          assert.isTrue(events[2]![0]?.hostAnswered);
          yield* TestClock.adjust("198 seconds");
          assert.equal(f.count.acquisitions, 1);
          assert.equal(f.count.uploads, 1);
          assert.equal(f.count.launches, 0);
          assert.equal(f.count.pairings, 0);
          yield* Deferred.succeed(f.releaseUpload, undefined);
          const result2 = yield* Fiber.join(second);
          const result3 = yield* Fiber.join(third);
          if ("type" in result2 || "type" in result3)
            return yield* Effect.die("Expected ready attachments");
          assert.notEqual(result2.pairingToken, result3.pairingToken);
          assert.equal(result2.attachmentId, result3.attachmentId);
          assert.deepEqual(f.count, {
            acquisitions: 1,
            uploads: 1,
            launches: 1,
            pairings: 2,
            forwards: 1,
            kills: 0,
          });
          assert.equal(events[0]!.length, detached);
          for (const window of [1, 2]) {
            assert.isAtLeast(answered[window]!, 1);
            const terminal = events[window]!.at(-1)!;
            assert.equal(terminal.phase, null);
            assert.equal(terminal.outcome, "ready");
            assert.equal(terminal.runtimeStatus?.state, "ready");
            assert.equal(terminal.attachmentId, result2.attachmentId);
          }
          assert.equal(new Set(events.flat().map((event) => event.operationId)).size, 1);
        }).pipe(Effect.provide(f.layer), Effect.scoped);
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect.each([false, true])(
    "published fallback policy changes require a separate preparation: %s",
    (changed) =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const admissions = yield* Queue.unbounded<PreparationAdmission>();
          const observed = yield* Deferred.make<void>();
          const options = {
            onPreparationAdmission: (admission: PreparationAdmission) => {
              Queue.offerUnsafe(admissions, admission);
            },
          };
          const first = yield* manager
            .ensureEnvironment(uploadTarget, options)
            .pipe(Effect.forkChild);
          const original = yield* Queue.take(admissions);
          yield* Deferred.await(f.uploadEntered);
          f.runner.publishedFallback = changed;
          const second = yield* manager
            .ensureEnvironment(uploadTarget, {
              ...options,
              onPreparationProgress: () => {
                Deferred.doneUnsafe(observed, Effect.void);
              },
            })
            .pipe(Effect.forkChild);
          yield* Deferred.await(observed);
          yield* Deferred.succeed(f.releaseUpload, undefined);
          yield* Fiber.join(first);
          yield* Fiber.join(second);
          const next = yield* Queue.take(admissions);
          assert.equal(next.disposition, changed ? "leader" : "join");
          assert.equal(next.operationId === original.operationId, !changed);
          assert.equal(f.count.uploads, 1);
        }).pipe(Effect.provide(f.layer), Effect.scoped);
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect("a failed per-caller pairing cannot fail the prepared runtime or another caller", () =>
    Effect.gen(function* () {
      const f = yield* makeEnsureFlightFixture;
      f.state.holdUpload = false;
      f.state.pairingFails = true;
      yield* Effect.gen(function* () {
        const manager = yield* SshEnvironmentManager;
        assert.isTrue(
          Exit.isFailure(
            yield* Effect.exit(
              manager.ensureEnvironment(uploadTarget, { issuePairingToken: true }),
            ),
          ),
        );
        const ready = yield* manager.readyEnvironment(uploadTarget);
        assert.equal(ready.remoteServerVersion, "1.2.3-preview.20260911.4");
        f.state.pairingFails = false;
        const next = yield* manager.ensureEnvironment(uploadTarget, { issuePairingToken: true });
        assert.notProperty(next, "type");
        assert.equal(f.count.uploads, 1);
        assert.equal(f.count.launches, 1);
        assert.equal(f.count.pairings, 2);
      }).pipe(Effect.provide(f.layer), Effect.scoped);
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect.each(["disconnect", "forget"] as const)(
    "%s during installation fences publication and settles the caller neutrally",
    (action) =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const terminal = yield* Deferred.make<DesktopSshPreparationProgress>();
          const caller = yield* Effect.exit(
            manager.ensureEnvironment(uploadTarget, {
              onPreparationProgress: (progress) => {
                if (progress.phase === null) Deferred.doneUnsafe(terminal, Exit.succeed(progress));
              },
            }),
          ).pipe(Effect.forkChild);
          yield* Deferred.await(f.uploadEntered);
          const invalidation = yield* (
            action === "disconnect"
              ? manager.disconnectEnvironment(uploadTarget)
              : manager.forgetEnvironment(uploadTarget, { stopRuntime: "no" })
          ).pipe(Effect.forkChild);
          assert.equal((yield* Deferred.await(terminal)).outcome, "superseded");
          const exit = yield* Fiber.join(caller);
          assert.isTrue(Exit.isFailure(exit));
          if (Exit.isFailure(exit))
            assert.include(Cause.pretty(exit.cause), "SshEnsureSupersededError");
          yield* Deferred.succeed(f.releaseUpload, undefined);
          yield* Fiber.join(invalidation);
          assert.equal(f.count.forwards, 0);
          assert.isTrue(Exit.isFailure(yield* Effect.exit(manager.readyEnvironment(uploadTarget))));
        }).pipe(Effect.provide(f.layer), Effect.scoped);
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect(
    "native deadline interrupts the actual upload at 900 seconds and clears active progress",
    () =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const events: DesktopSshPreparationProgress[] = [];
          const caller = yield* Effect.exit(
            manager.ensureEnvironment(uploadTarget, {
              onPreparationProgress: (progress) => events.push(progress),
            }),
          ).pipe(Effect.forkChild);
          yield* Deferred.await(f.uploadEntered);
          yield* TestClock.adjust("15 minutes");
          const exit = yield* Fiber.join(caller);
          assert.isTrue(Exit.isFailure(exit));
          if (Exit.isFailure(exit)) {
            const error = Cause.findErrorOption(exit.cause);
            assert.instanceOf(
              error._tag === "Some" ? error.value : undefined,
              SshPreparationTimeoutError,
            );
          }
          assert.equal(events.at(-1)?.outcome, "failed");
          assert.equal(events.at(-1)?.remainingMs, 0);
          assert.equal(f.count.launches, 0);
          assert.isTrue(Exit.isFailure(yield* Effect.exit(manager.readyEnvironment(uploadTarget))));
        }).pipe(Effect.provide(f.layer), Effect.scoped);
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect(
    "disconnect while pairing prevents a stale credential result without changing shared worker ownership",
    () =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        f.state.holdUpload = false;
        f.state.holdPairing = true;
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const superseded = yield* Deferred.make<void>();
          const caller = yield* Effect.exit(
            manager.ensureEnvironment(uploadTarget, {
              issuePairingToken: true,
              onPreparationProgress: (progress) => {
                if (progress.outcome === "superseded") Deferred.doneUnsafe(superseded, Exit.void);
              },
            }),
          ).pipe(Effect.forkChild);
          yield* Deferred.await(f.pairingEntered);
          const fence = yield* Deferred.make<void>();
          // Generation changes before disconnect waits for pairing's target lock.
          const disconnect = yield* manager.disconnectEnvironment(uploadTarget).pipe(
            Effect.onExit(() => Deferred.succeed(fence, undefined)),
            Effect.forkChild,
          );
          yield* Deferred.await(superseded);
          yield* Deferred.succeed(f.releasePairing, undefined);
          const exit = yield* Fiber.join(caller);
          assert.isTrue(Exit.isFailure(exit));
          if (Exit.isFailure(exit)) {
            const error = Cause.findErrorOption(exit.cause);
            assert.instanceOf(
              error._tag === "Some" ? error.value : undefined,
              SshEnsureSupersededError,
            );
          }
          yield* Fiber.join(disconnect);
          yield* Deferred.await(fence);
          assert.equal(f.count.pairings, 1);
          assert.equal(f.count.kills, 1);
        }).pipe(Effect.provide(f.layer), Effect.scoped);
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );

  it.effect(
    "worker owns one operation-correlated cost after the initiating request's cost closes",
    () =>
      Effect.gen(function* () {
        const f = yield* makeEnsureFlightFixture;
        const records: Readonly<Record<string, unknown>>[] = [];
        const logger = Logger.make(({ fiber, message }) => {
          if (String(message) === "ssh.reconnect.cost")
            records.push(fiber.getRef(References.CurrentLogAnnotations));
        });
        yield* Effect.gen(function* () {
          const manager = yield* SshEnvironmentManager;
          const admissions = yield* Queue.unbounded<PreparationAdmission>();
          const cost = { active: true, spawns: 0, authentications: 0, steps: {} };
          const first = yield* manager
            .ensureEnvironment(uploadTarget, {
              onPreparationAdmission: (admission) => {
                Queue.offerUnsafe(admissions, admission);
              },
            })
            .pipe(Effect.provideService(SshReconnectCost, cost), Effect.forkChild);
          const admission = yield* Queue.take(admissions);
          yield* Deferred.await(f.uploadEntered);
          yield* Fiber.interrupt(first);
          cost.active = false;
          const snapshot = { ...cost, steps: { ...cost.steps } };
          const joined = yield* manager
            .ensureEnvironment(uploadTarget, {
              onPreparationAdmission: (value) => {
                Queue.offerUnsafe(admissions, value);
              },
            })
            .pipe(Effect.forkChild);
          assert.equal((yield* Queue.take(admissions)).disposition, "join");
          yield* TestClock.adjust("258 seconds");
          yield* Deferred.succeed(f.releaseUpload, undefined);
          yield* Fiber.join(joined);
          assert.deepEqual(cost, snapshot);
          assert.lengthOf(records, 1);
          assert.equal(records[0]?.operationId, admission.operationId);
          assert.isAtLeast(Number(records[0]?.wallMs), 258_000);
          assert.isAtLeast(Number(records[0]?.spawns), 3);
        }).pipe(
          Effect.provide(
            Layer.mergeAll(f.layer, Logger.layer([logger], { mergeWithExisting: false })),
          ),
          Effect.provideService(References.MinimumLogLevel, "Info"),
          Effect.scoped,
        );
      }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)), Effect.scoped),
  );
});
