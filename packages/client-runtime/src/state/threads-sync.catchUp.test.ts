import {
  ORCHESTRATION_V2_WS_METHODS,
  TurnItemId,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
} from "@goat2/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { HttpClient, HttpClientResponse } from "effect/http";

import { NO_REFUSED_ROUTES, type SupervisorConnectionState } from "../connection/model.ts";
import { makeEnvironmentThreadState, type EnvironmentThreadState } from "./threads.ts";
import { awaitThreadState, synchronized, titleUpdated } from "./threadsSyncFixtures.ts";
import {
  BASE_PROJECTION,
  CACHED_SNAPSHOT_SEQUENCE,
  THREAD_ID,
  makeHarness,
} from "./threadsSync.testkit.ts";

const CONNECTED_STATE: SupervisorConnectionState = {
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

describe("EnvironmentThreads catch-up coalescing and bounded loadEarlier", () => {
  it.effect(
    "coalesces multi-event replay until synchronized and commits in a single emission",
    () =>
      Effect.gen(function* () {
        const harness = yield* makeHarness({ cached: BASE_PROJECTION, completionMarker: true });
        yield* awaitThreadState(
          harness.observed,
          (value) => value.status === "synchronizing" && Option.isSome(value.data),
        );
        expect(yield* Ref.get(harness.lastRequestCompletionMarker)).toBe(true);
        yield* Queue.clear(harness.observed);

        yield* Queue.offer(
          harness.inputs,
          titleUpdated("Intermediate title", CACHED_SNAPSHOT_SEQUENCE + 1),
        );
        yield* Queue.offer(
          harness.inputs,
          titleUpdated("Caught-up title", CACHED_SNAPSHOT_SEQUENCE + 2),
        );
        yield* Queue.offer(harness.inputs, synchronized());

        const emissions: EnvironmentThreadState[] = [];
        const live = yield* Queue.take(harness.observed).pipe(
          Effect.tap((value) =>
            Effect.sync(() => {
              emissions.push(value);
            }),
          ),
          Effect.repeat({ until: (value) => value.status === "live" }),
        );
        expect(emissions).toHaveLength(1);
        expect(Option.getOrThrow(live.data).thread.title).toBe("Caught-up title");
        expect(live.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 2);
      }),
  );

  it.effect(
    "warm live resume stays live when up to date and only flips synchronizing when behind",
    () =>
      Effect.gen(function* () {
        const resumeCache: NonNullable<Parameters<typeof makeEnvironmentThreadState>[1]> = {
          snapshot: undefined,
          owner: undefined,
        };
        yield* Effect.scoped(
          Effect.gen(function* () {
            const initial = yield* makeHarness({
              cached: BASE_PROJECTION,
              completionMarker: true,
              resumeCache,
              initialConnectionState: CONNECTED_STATE,
            });
            yield* Queue.offer(initial.inputs, synchronized());
            yield* awaitThreadState(initial.observed, (value) => value.status === "live");
          }),
        );

        // 1) Up-to-date warm resume never flashes "synchronizing".
        yield* Effect.scoped(
          Effect.gen(function* () {
            const resumed = yield* makeHarness({
              completionMarker: true,
              resumeCache,
              initialConnectionState: CONNECTED_STATE,
            });
            yield* SubscriptionRef.changes(resumed.subscriptionCount).pipe(
              Stream.filter((count) => count >= 1),
              Stream.runHead,
            );
            expect((yield* SubscriptionRef.get(resumed.threadState)).status).toBe("live");

            const observedDuringResume: EnvironmentThreadState[] = [];
            yield* Queue.clear(resumed.observed);
            yield* Queue.offerAll(resumed.inputs, [
              synchronized(),
              titleUpdated("Fresh live edit", CACHED_SNAPSHOT_SEQUENCE + 1),
            ]);
            const updated = yield* Queue.take(resumed.observed).pipe(
              Effect.tap((value) =>
                Effect.sync(() => {
                  observedDuringResume.push(value);
                }),
              ),
              Effect.repeat({
                until: (value) => Option.getOrNull(value.data)?.thread.title === "Fresh live edit",
              }),
            );
            expect(updated.status).toBe("live");
            expect(observedDuringResume.some((value) => value.status === "synchronizing")).toBe(
              false,
            );
          }),
        );

        // 2) Behind warm resume flips to "synchronizing" when replay arrives without synchronized,
        // then commits all buffered events + live status together on synchronized.
        const behind = yield* makeHarness({
          completionMarker: true,
          resumeCache,
          initialConnectionState: CONNECTED_STATE,
        });
        yield* SubscriptionRef.changes(behind.subscriptionCount).pipe(
          Stream.filter((count) => count >= 1),
          Stream.runHead,
        );
        expect((yield* SubscriptionRef.get(behind.threadState)).status).toBe("live");
        yield* Queue.clear(behind.observed);

        yield* Queue.offer(behind.inputs, titleUpdated("Buffered 1", CACHED_SNAPSHOT_SEQUENCE + 2));
        const syncing = yield* awaitThreadState(
          behind.observed,
          (value) => value.status === "synchronizing",
        );
        expect(Option.getOrThrow(syncing.data).thread.title).toBe("Fresh live edit");

        yield* Queue.offerAll(behind.inputs, [
          titleUpdated("Buffered 2", CACHED_SNAPSHOT_SEQUENCE + 3),
          synchronized(),
        ]);
        const caughtUp = yield* awaitThreadState(
          behind.observed,
          (value) => value.status === "live",
        );
        expect(Option.getOrThrow(caughtUp.data).thread.title).toBe("Buffered 2");
        expect(caughtUp.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 3);
      }),
  );

  it.effect("drops late items and buffered catch-up from a superseded subscription attempt", () =>
    Effect.gen(function* () {
      const attempt1Queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const attempt2Queue = yield* Queue.unbounded<OrchestrationV2ThreadStreamItem>();
      const attempt1Started = yield* Deferred.make<void>();
      const attempt2Started = yield* Deferred.make<void>();
      let attemptNumber = 0;
      const harness = yield* makeHarness({ cached: BASE_PROJECTION, completionMarker: true });
      const currentSession = Option.getOrThrow(
        yield* SubscriptionRef.get(harness.supervisorSession),
      );
      const makeAttemptSession = (
        queue: Queue.Queue<OrchestrationV2ThreadStreamItem>,
        started: Deferred.Deferred<void>,
      ) => ({
        ...currentSession,
        client: {
          ...currentSession.client,
          [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: () =>
            Stream.unwrap(
              Effect.sync(() => {
                attemptNumber += 1;
              }).pipe(
                Effect.andThen(Deferred.succeed(started, undefined)),
                Effect.as(Stream.fromQueue(queue)),
              ),
            ),
        } as typeof currentSession.client,
      });

      yield* SubscriptionRef.set(
        harness.supervisorSession,
        Option.some(makeAttemptSession(attempt1Queue, attempt1Started)),
      );
      yield* Deferred.await(attempt1Started);
      yield* Queue.offer(
        attempt1Queue,
        titleUpdated("Attempt 1 stale", CACHED_SNAPSHOT_SEQUENCE + 1),
      );

      yield* SubscriptionRef.set(
        harness.supervisorSession,
        Option.some(makeAttemptSession(attempt2Queue, attempt2Started)),
      );
      yield* Deferred.await(attempt2Started);
      yield* Queue.offerAll(attempt1Queue, [
        titleUpdated("Attempt 1 late override", CACHED_SNAPSHOT_SEQUENCE + 99),
        synchronized(),
      ]);
      yield* Queue.offer(attempt2Queue, synchronized());

      const synced = yield* awaitThreadState(harness.observed, (value) => value.status === "live");
      expect(attemptNumber).toBe(2);
      expect(synced.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE);
      expect(Option.getOrThrow(synced.data).thread.title).toBe(BASE_PROJECTION.thread.title);

      yield* Queue.offer(
        attempt2Queue,
        titleUpdated("Attempt 2 canonical", CACHED_SNAPSHOT_SEQUENCE + 1),
      );
      const live = yield* awaitThreadState(
        harness.observed,
        (value) => Option.getOrNull(value.data)?.thread.title === "Attempt 2 canonical",
      );
      expect(live.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 1);
    }),
  );

  it.effect(
    "marks historyExpanded snapshots as expanded and does not persist them into SQLite cache",
    () =>
      Effect.gen(function* () {
        const harness = yield* makeHarness({
          threadSnapshotPagination: true,
          completionMarker: true,
        });
        yield* Queue.offerAll(harness.inputs, [
          {
            kind: "snapshot",
            snapshotSequence: 10,
            projection: {
              ...BASE_PROJECTION,
              thread: { ...BASE_PROJECTION.thread, title: "Expanded History Thread" },
            },
            hasMoreHistory: true,
            historyCursor: "goat2:before:50",
            historyExpanded: true,
          },
          synchronized(),
        ]);

        const live = yield* awaitThreadState(
          harness.observed,
          (value) =>
            value.status === "live" &&
            Option.getOrNull(value.data)?.thread.title === "Expanded History Thread",
        );
        expect(live.history.expanded).toBe(true);
        expect(live.history.hasMoreHistory).toBe(true);
        expect(live.history.historyCursor).toBe("goat2:before:50");
        expect(yield* Ref.get(harness.savedThreads)).toHaveLength(0);
      }),
  );

  it.effect(
    "caps automatic loadEarlier continuation at 3 pages when no turn start is encountered",
    () =>
      Effect.gen(function* () {
        const at = DateTime.makeUnsafe("2026-06-20T00:00:00.000Z");
        const command = (id: string, ordinal: number): OrchestrationV2TurnItem => ({
          id: TurnItemId.make(id),
          threadId: THREAD_ID,
          runId: null,
          nodeId: null,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal,
          status: "completed",
          title: null,
          startedAt: at,
          completedAt: at,
          updatedAt: at,
          type: "command_execution",
          input: `run ${id}`,
          output: "",
          exitCode: 0,
        });
        const localRow = (item: OrchestrationV2TurnItem, position: number) => ({
          position,
          visibility: "local" as const,
          sourceThreadId: THREAD_ID,
          sourceItemId: item.id,
          item,
        });
        const tail = command("tail", 10);
        const requests: string[] = [];
        const harness = yield* makeHarness({
          cached: {
            ...BASE_PROJECTION,
            turnItems: [tail],
            visibleTurnItems: [localRow(tail, 0)],
          },
          cachedHistory: { historyCursor: "5", hasMoreHistory: true },
          historyHttpClient: HttpClient.make((request, url) => {
            const cursor = url.searchParams.get("cursor")!;
            requests.push(cursor);
            const n = Number(cursor);
            return Effect.succeed(
              HttpClientResponse.fromWeb(
                request,
                Response.json({
                  snapshotSequence: CACHED_SNAPSHOT_SEQUENCE,
                  items: [localRow(command(`work-${n}`, n), 0)],
                  nextCursor: n > 1 ? String(n - 1) : null,
                  hasMoreHistory: n > 1,
                }),
              ),
            );
          }),
        });

        expect(yield* harness.loadEarlier()).toEqual({ _tag: "loaded" });
        expect(requests).toEqual(["5", "4", "3"]);
        expect((yield* SubscriptionRef.get(harness.threadState)).history).toMatchObject({
          historyCursor: "2",
          hasMoreHistory: true,
          loading: false,
        });

        expect(yield* harness.loadEarlier()).toEqual({ _tag: "loaded" });
        expect(requests).toEqual(["5", "4", "3", "2", "1"]);
        expect((yield* SubscriptionRef.get(harness.threadState)).history).toMatchObject({
          historyCursor: null,
          hasMoreHistory: false,
          loading: false,
        });
      }),
  );

  it.effect(
    "cold open renders a socket snapshot immediately before synchronized while buffering trailing replay events",
    () =>
      Effect.gen(function* () {
        const harness = yield* makeHarness({
          completionMarker: true,
          initialConnectionState: CONNECTED_STATE,
        });
        yield* SubscriptionRef.changes(harness.subscriptionCount).pipe(
          Stream.filter((count) => count >= 1),
          Stream.runHead,
        );
        yield* Queue.clear(harness.observed);

        yield* Queue.offerAll(harness.inputs, [
          {
            kind: "snapshot",
            snapshotSequence: CACHED_SNAPSHOT_SEQUENCE,
            projection: BASE_PROJECTION,
            historyCursor: "cursor-1",
            hasMoreHistory: true,
          },
          titleUpdated("Trailing replay title", CACHED_SNAPSHOT_SEQUENCE + 1),
        ]);

        const rendered = yield* awaitThreadState(harness.observed, (value) =>
          Option.isSome(value.data),
        );
        expect(rendered.status).toBe("synchronizing");
        expect(Option.getOrThrow(rendered.data).thread.title).toBe(BASE_PROJECTION.thread.title);
        expect(rendered.history).toMatchObject({
          historyCursor: "cursor-1",
          hasMoreHistory: true,
        });

        yield* Queue.offer(harness.inputs, synchronized());
        const live = yield* awaitThreadState(harness.observed, (value) => value.status === "live");
        expect(Option.getOrThrow(live.data).thread.title).toBe("Trailing replay title");
        expect(live.sequence).toBe(CACHED_SNAPSHOT_SEQUENCE + 1);
      }),
  );
});
