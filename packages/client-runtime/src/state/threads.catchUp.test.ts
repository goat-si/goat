import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, ORCHESTRATION_V2_WS_METHODS, type OrchestrationV2ThreadStreamItem } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";

import {
  NO_REFUSED_ROUTES,
  PrimaryConnectionTarget,
  type PreparedConnection,
  type SupervisorConnectionState,
} from "../connection/model.ts";
import * as ConnectionWakeups from "../connection/wakeups.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as Persistence from "../platform/persistence.ts";
import type { WsRpcProtocolClient } from "../rpc/protocol.ts";
import * as RpcSession from "../rpc/session.ts";
import {
  makeEnvironmentThreadState,
  requestThreadCatchUp,
  type EnvironmentThreadState,
  type ThreadCatchUpOutcome,
} from "./threads.ts";
import * as ThreadSnapshotLoader from "./threadSnapshotHttp.ts";
import { deleted, synchronized, testSession, titleUpdated } from "./threadsSyncFixtures.ts";
import { BASE_PROJECTION, CACHED_SNAPSHOT_SEQUENCE, THREAD_ID } from "./threadsSync.testkit.ts";

const CONNECTED: SupervisorConnectionState = {
  desired: true,
  network: "online",
  phase: "connected",
  stage: null,
  attempt: 1,
  generation: 1,
  lastFailure: null,
  retryAt: null,
  refusedRouteIds: NO_REFUSED_ROUTES,
};

interface Subscription {
  readonly afterSequence: number | undefined;
  readonly inputs: Queue.Queue<OrchestrationV2ThreadStreamItem | Error>;
}

// One input queue per subscription attempt, so a test can feed an old attempt after a new one opened.
const mountThread = Effect.fn("threads.catchUp.test.mountThread")(function* (
  name: string,
  options: { readonly completionMarker: boolean },
) {
  const target = new PrimaryConnectionTarget({
    environmentId: EnvironmentId.make(`catch-up-${name}`),
    label: "Catch-up environment",
    httpBaseUrl: "https://environment.example.test",
    wsBaseUrl: "wss://environment.example.test",
  });
  const prepared: PreparedConnection = {
    environmentId: target.environmentId,
    label: target.label,
    httpBaseUrl: target.httpBaseUrl,
    socketUrl: target.wsBaseUrl,
    httpAuthorization: null,
    target,
  };
  const subscriptions = yield* SubscriptionRef.make<ReadonlyArray<Subscription>>([]);
  const client = {
    [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (input: { readonly afterSequence?: number }) =>
      Stream.unwrap(
        Effect.gen(function* () {
          const inputs = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem | Error>();
          yield* SubscriptionRef.update(subscriptions, (current) => [
            ...current,
            { afterSequence: input.afterSequence, inputs },
          ]);
          return Stream.fromQueue(inputs).pipe(
            Stream.mapEffect((item) =>
              item instanceof Error ? Effect.fail(item) : Effect.succeed(item),
            ),
          );
        }),
      ),
  } as unknown as WsRpcProtocolClient;
  const supervisor = EnvironmentSupervisor.EnvironmentSupervisor.of({
    target,
    state: yield* SubscriptionRef.make(CONNECTED),
    session: yield* SubscriptionRef.make<Option.Option<RpcSession.RpcSession>>(
      Option.some(testSession(client, options)),
    ),
    prepared: yield* SubscriptionRef.make<Option.Option<PreparedConnection>>(Option.some(prepared)),
    connect: Effect.void,
    disconnect: Effect.void,
    retryNow: Effect.void,
  });
  const cache = Persistence.EnvironmentCacheStore.of({
    loadShellMeta: () => Effect.succeedNone,
    saveShellMeta: () => Effect.void,
    loadShell: () => Effect.succeedNone,
    saveShell: () => Effect.void,
    loadThread: () =>
      Effect.succeed(
        Option.some({ snapshotSequence: CACHED_SNAPSHOT_SEQUENCE, projection: BASE_PROJECTION }),
      ),
    saveThread: () => Effect.void,
    removeThread: () => Effect.void,
    loadServerConfig: () => Effect.succeedNone,
    saveServerConfig: () => Effect.void,
    loadVcsRefs: () => Effect.succeedNone,
    saveVcsRefs: () => Effect.void,
    removeVcsRefs: () => Effect.void,
    clearVcsRefs: () => Effect.void,
    clear: () => Effect.void,
  });
  const scope = yield* Scope.make();
  const state = yield* makeEnvironmentThreadState(THREAD_ID).pipe(
    Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
    Effect.provideService(Persistence.EnvironmentCacheStore, cache),
    Effect.provideService(
      ThreadSnapshotLoader.ThreadSnapshotLoader,
      ThreadSnapshotLoader.ThreadSnapshotLoader.of({
        load: () => Effect.succeed({ _tag: "unavailable" } as const),
      }),
    ),
    Effect.provideService(
      ConnectionWakeups.ConnectionWakeups,
      ConnectionWakeups.ConnectionWakeups.of({ changes: Stream.never }),
    ),
    Scope.provide(scope),
  );
  yield* Effect.addFinalizer(() => Scope.close(scope, Exit.void));

  const subscription = (index: number) =>
    SubscriptionRef.changes(subscriptions).pipe(
      Stream.filter((current) => current.length > index),
      Stream.runHead,
      Effect.map((current) => Option.getOrThrow(current)[index]!),
    );
  const awaitState = (predicate: (value: EnvironmentThreadState) => boolean) =>
    SubscriptionRef.changes(state).pipe(Stream.filter(predicate), Stream.runHead, Effect.asVoid);

  return {
    environmentId: target.environmentId,
    state,
    subscriptions,
    subscription,
    awaitState,
    dispose: Scope.close(scope, Exit.void),
  };
});

// Lets the fibers and promise callbacks that a step woke run to a quiet point: a fixed number of
// zero-delay macrotask turns, so the result does not depend on how loaded the machine is.
const settle = Effect.promise(async () => {
  for (let turn = 0; turn < 20; turn += 1) {
    // discipline-allow: test-fixed-sleep zero-delay macrotask turn; no child process or deadline
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  }
});

const track = (pending: Promise<ThreadCatchUpOutcome>) => {
  const seen: { outcome: ThreadCatchUpOutcome | undefined } = { outcome: undefined };
  void pending.then((outcome) => {
    seen.outcome = outcome;
  });
  return seen;
};

describe("requestThreadCatchUp", () => {
  it.effect("ignores a marker from the attempt that was running when the request came", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("stale", { completionMarker: true });
      const first = yield* thread.subscription(0);
      yield* thread.awaitState((value) => value.status === "synchronizing");

      yield* Queue.offer(first.inputs, titleUpdated("Old attempt", CACHED_SNAPSHOT_SEQUENCE + 1));
      yield* Queue.offer(first.inputs, synchronized());
      // The request lands while the old attempt's marker is still being applied.
      yield* thread.awaitState((value) => value.status === "live");
      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const seen = track(pending);
      const second = yield* thread.subscription(1);
      // A late marker on the old attempt's stream is not this attempt's either.
      yield* Queue.offer(first.inputs, synchronized());
      yield* settle;
      expect(seen.outcome).toBeUndefined();

      yield* Queue.offer(second.inputs, synchronized());
      expect(yield* Effect.promise(() => pending)).toBe("synchronized");
    }),
  );

  it.effect("settles synchronized on the new attempt's marker and resumes from the cursor", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("bound", { completionMarker: true });
      const first = yield* thread.subscription(0);
      yield* Queue.offer(first.inputs, titleUpdated("Caught up", CACHED_SNAPSHOT_SEQUENCE + 2));
      yield* Queue.offer(first.inputs, synchronized());
      yield* thread.awaitState((value) => value.status === "live");
      yield* settle;

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const seen = track(pending);
      const second = yield* thread.subscription(1);
      expect(second.afterSequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 2);
      yield* settle;
      expect(seen.outcome).toBeUndefined();

      yield* Queue.offer(second.inputs, titleUpdated("Newer", CACHED_SNAPSHOT_SEQUENCE + 3));
      yield* Queue.offer(second.inputs, synchronized());
      expect(yield* Effect.promise(() => pending)).toBe("synchronized");
      expect(Option.getOrThrow((yield* SubscriptionRef.get(thread.state)).data).thread.title).toBe(
        "Newer",
      );
    }),
  );

  it.effect("concurrent requests share one resubscribe and one outcome", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("shared", { completionMarker: true });
      yield* thread.subscription(0);

      const one = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const two = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const second = yield* thread.subscription(1);
      yield* Queue.offer(second.inputs, synchronized());

      expect(yield* Effect.promise(() => Promise.all([one, two]))).toEqual([
        "synchronized",
        "synchronized",
      ]);
      yield* settle;
      expect((yield* SubscriptionRef.get(thread.subscriptions)).length).toBe(2);
    }),
  );

  it.effect("a host without the completion marker leaves the catch-up unconfirmed", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("legacy", { completionMarker: false });
      yield* thread.subscription(0);

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      yield* thread.subscription(1);

      expect(yield* Effect.promise(() => pending)).toBe("unconfirmed");
    }),
  );

  it.effect("a failure of the attempt the catch-up waits on fails it", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("stream-failure", { completionMarker: true });
      yield* thread.subscription(0);

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const second = yield* thread.subscription(1);
      yield* Queue.offer(second.inputs, new Error("subscription refused"));

      expect(yield* Effect.promise(() => pending)).toBe("failed");
    }),
  );

  it.effect("disposing the thread state fails a pending catch-up", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("disposed", { completionMarker: true });
      yield* thread.subscription(0);

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      yield* thread.subscription(1);
      yield* thread.dispose;

      expect(yield* Effect.promise(() => pending)).toBe("failed");
      expect(yield* Effect.promise(() => requestThreadCatchUp(thread.environmentId, THREAD_ID))).toBe(
        "unavailable",
      );
    }),
  );

  it.effect("a deleted thread fails the catch-up", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("deleted", { completionMarker: true });
      yield* thread.subscription(0);

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID);
      const second = yield* thread.subscription(1);
      yield* Queue.offer(second.inputs, deleted(CACHED_SNAPSHOT_SEQUENCE + 1));
      yield* Queue.offer(second.inputs, synchronized());

      expect(yield* Effect.promise(() => pending)).toBe("failed");
    }),
  );

  it.effect("a thread with no mounted state is unavailable", () =>
    Effect.gen(function* () {
      expect(
        yield* Effect.promise(() =>
          requestThreadCatchUp(EnvironmentId.make("catch-up-nowhere"), THREAD_ID),
        ),
      ).toBe("unavailable");
    }),
  );

  it.effect("times out when no marker arrives within the budget", () =>
    Effect.gen(function* () {
      const thread = yield* mountThread("timeout", { completionMarker: true });
      yield* thread.subscription(0);

      const pending = requestThreadCatchUp(thread.environmentId, THREAD_ID, { timeoutMs: 30 });
      yield* thread.subscription(1);

      expect(yield* Effect.promise(() => pending)).toBe("timeout");
    }),
  );
});
