import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, EventId, TurnItemId } from "@goat2/contracts";
import * as Effect from "effect/Effect";

import {
  CACHE_WRITE_MAX_SCROLL_WAIT_MS,
  CACHE_WRITE_SCROLL_IDLE_MS,
  THREAD_CACHE_MAX_PAYLOAD_BYTES,
  decodeStoredThreadSnapshot,
  encodeStoredThreadSnapshot,
  isCacheWriteScrollActive,
  makeCacheWriteSlicer,
  noteCacheWriteScrollActivity,
} from "./threadCacheEncoding.ts";
import { applyOrchestrationV2ProjectionEvent } from "../state/orchestrationV2Projection.ts";
import { v2Now, v2Projection, v2ThreadId } from "../state/orchestrationV2TestFixtures.ts";
import type { OrchestrationV2ThreadProjection } from "@goat2/contracts";

const environmentId = EnvironmentId.make("thread-cache-encoding-test");

function withNotice(
  projection: OrchestrationV2ThreadProjection,
  index: number,
  message: string,
): OrchestrationV2ThreadProjection {
  const next = applyOrchestrationV2ProjectionEvent(projection, {
    id: EventId.make("notice-event-" + index),
    type: "turn-item.updated",
    threadId: v2ThreadId,
    occurredAt: v2Now,
    payload: {
      id: TurnItemId.make("notice-" + index),
      threadId: v2ThreadId,
      runId: null,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: index,
      status: "completed" as const,
      title: null,
      startedAt: v2Now,
      completedAt: v2Now,
      updatedAt: v2Now,
      type: "system_notice" as const,
      message,
    },
  });
  if (next === null) throw new Error("Expected a projection");
  return next;
}

const record = (projection: OrchestrationV2ThreadProjection) => ({
  environmentId,
  threadId: v2ThreadId,
  snapshot: { snapshotSequence: 7, projection },
});

const immediate = { waitHost: () => Effect.void, isScrolling: () => false } as const;

describe("thread cache encoding", () => {
  it.effect("round-trips a record encoded row by row", () =>
    Effect.gen(function* () {
      let projection = v2Projection;
      for (let index = 1; index <= 5; index += 1) {
        projection = withNotice(projection, index, "notice " + index);
      }
      const payload = yield* encodeStoredThreadSnapshot(record(projection), immediate);
      const decoded = yield* decodeStoredThreadSnapshot(payload);
      expect(decoded.snapshot.projection).toEqual(projection);
      expect(decoded.snapshot.snapshotSequence).toBe(7);
      expect(JSON.parse(payload).snapshot.projection.turnItems.length).toBeLessThanOrEqual(5);
    }),
  );

  it.effect("re-encodes only the rows a streaming update replaced", () =>
    Effect.gen(function* () {
      let projection = v2Projection;
      for (let index = 1; index <= 3; index += 1) {
        projection = withNotice(projection, index, "notice " + index);
      }
      // Count reads of one unchanged row; the reducer keeps it by reference.
      let reads = 0;
      const original = projection.turnItems[0]!;
      const watched = new Proxy(original, {
        get(target, key, receiver) {
          if (key === "message") reads += 1;
          return Reflect.get(target, key, receiver);
        },
      });
      projection = {
        ...projection,
        turnItems: projection.turnItems.map((item) => (item === original ? watched : item)),
        visibleTurnItems: projection.visibleTurnItems.map((row) =>
          row.item === original ? { ...row, item: watched } : row,
        ),
      };
      yield* encodeStoredThreadSnapshot(record(projection), immediate);
      expect(reads).toBeGreaterThan(0);

      const appended = withNotice(projection, 4, "notice 4");
      expect(appended.turnItems).toContain(watched);
      reads = 0;
      const payload = yield* encodeStoredThreadSnapshot(record(appended), immediate);
      expect(reads).toBe(0);
      const decoded = yield* decodeStoredThreadSnapshot(payload);
      expect(decoded.snapshot.projection.turnItems.map((item) => item.id)).toEqual(
        appended.turnItems.map((item) => item.id),
      );
    }),
  );

  it.effect("refuses a record past the 4 MiB cap", () =>
    Effect.gen(function* () {
      const projection = withNotice(v2Projection, 1, "x".repeat(4 * 1024 * 1024));
      const result = yield* encodeStoredThreadSnapshot(record(projection), immediate).pipe(
        Effect.flip,
      );
      expect(result._tag).toBe("ThreadCacheTooLarge");
      expect(THREAD_CACHE_MAX_PAYLOAD_BYTES).toBe(4 * 1024 * 1024);
    }),
  );

  it.effect("counts UTF-8 bytes against the cap, not UTF-16 units", () =>
    Effect.gen(function* () {
      // 1.5 Mi three-byte characters: 1.5 Mi UTF-16 units but 4.5 MiB of UTF-8.
      const projection = withNotice(v2Projection, 1, "가".repeat(1.5 * 1024 * 1024));
      const result = yield* encodeStoredThreadSnapshot(record(projection), immediate).pipe(
        Effect.flip,
      );
      expect(result._tag).toBe("ThreadCacheTooLarge");
    }),
  );

  it.effect("stops a write that a newer write of the same thread superseded", () =>
    Effect.gen(function* () {
      let projection = v2Projection;
      for (let index = 1; index <= 3; index += 1) {
        projection = withNotice(projection, index, "superseded " + index);
      }
      let clock = 0;
      let superseded = false;
      const result = yield* encodeStoredThreadSnapshot(record(projection), {
        ...immediate,
        // Every row encode uses up a whole 2 ms slice.
        now: () => (clock += 5),
        waitHost: () =>
          Effect.sync(() => {
            superseded = true;
          }),
        isSuperseded: () => superseded,
      }).pipe(Effect.flip);
      expect(result._tag).toBe("CacheWriteSuperseded");
    }),
  );
});

describe("cooperative cache write slicing", () => {
  it.effect("gives the host a turn once a 2 ms slice is used up", () =>
    Effect.gen(function* () {
      let clock = 0;
      const waits: Array<number> = [];
      const slicer = makeCacheWriteSlicer({
        now: () => clock,
        waitHost: (ms) => Effect.sync(() => void waits.push(ms)),
        isScrolling: () => false,
      });
      clock = 1;
      yield* slicer.checkpoint;
      expect(waits).toEqual([]);
      clock = 2;
      yield* slicer.checkpoint;
      expect(waits).toEqual([0]);
      clock = 3;
      yield* slicer.checkpoint;
      expect(waits).toEqual([0]);
    }),
  );

  it.effect("waits while the user scrolls, bounded so a write is never starved", () =>
    Effect.gen(function* () {
      const waits: Array<number> = [];
      let scrollingTurns = 2;
      const slicer = makeCacheWriteSlicer({
        now: () => 0,
        waitHost: (ms) => Effect.sync(() => void waits.push(ms)),
        isScrolling: () => scrollingTurns-- > 0,
      });
      yield* slicer.start;
      expect(waits).toEqual([CACHE_WRITE_SCROLL_IDLE_MS, CACHE_WRITE_SCROLL_IDLE_MS]);

      waits.length = 0;
      const endless = makeCacheWriteSlicer({
        now: () => 0,
        waitHost: (ms) => Effect.sync(() => void waits.push(ms)),
        isScrolling: () => true,
      });
      yield* endless.start;
      expect(waits.length).toBe(CACHE_WRITE_MAX_SCROLL_WAIT_MS / CACHE_WRITE_SCROLL_IDLE_MS);
    }),
  );

  it("reports scroll activity for 250 ms after the last scroll event", () => {
    noteCacheWriteScrollActivity(10_000);
    expect(isCacheWriteScrollActive(10_000 + CACHE_WRITE_SCROLL_IDLE_MS - 1)).toBe(true);
    expect(isCacheWriteScrollActive(10_000 + CACHE_WRITE_SCROLL_IDLE_MS)).toBe(false);
  });

  it.effect("bounds the scroll wait of one write over all its slices together", () =>
    Effect.gen(function* () {
      let clock = 0;
      const waits: Array<number> = [];
      const slicer = makeCacheWriteSlicer({
        now: () => clock,
        waitHost: (ms) => Effect.sync(() => void waits.push(ms)),
        isScrolling: () => true,
      });
      yield* slicer.start;
      for (let slice = 0; slice < 3; slice += 1) {
        clock += 5;
        yield* slicer.checkpoint;
      }
      const scrollWaits = waits.filter((ms) => ms === CACHE_WRITE_SCROLL_IDLE_MS).length;
      expect(scrollWaits * CACHE_WRITE_SCROLL_IDLE_MS).toBe(CACHE_WRITE_MAX_SCROLL_WAIT_MS);
    }),
  );
});
