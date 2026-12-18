import { describe, expect, it } from "vite-plus/test";
import * as Option from "effect/Option";
import {
  createThreadRetention,
  createThreadResumeRetention,
  estimateThreadSnapshotBytes,
  THREAD_SNAPSHOT_DESKTOP_MAX_BYTES,
  THREAD_SNAPSHOT_MOBILE_MAX_BYTES,
} from "./threadRetention.ts";
import type { ThreadResumeCache, ThreadResumeSnapshot } from "./threadResumeCache.ts";
import { v2Now, v2Projection, v2ThreadId } from "./orchestrationV2TestFixtures.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE } from "./threadState.ts";
import { MessageId, RunId, TurnItemId, type OrchestrationV2TurnItem } from "@goat2/contracts";

function makeSnapshotWithTextBytes(charCount: number): ThreadResumeSnapshot {
  const text = "x".repeat(charCount);
  const item: OrchestrationV2TurnItem = {
    id: TurnItemId.make("item-1"),
    threadId: v2ThreadId,
    runId: RunId.make("run-1"),
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "completed",
    title: null,
    startedAt: v2Now,
    completedAt: v2Now,
    updatedAt: v2Now,
    type: "assistant_message",
    messageId: MessageId.make("msg-1"),
    text,
    streaming: false,
  };
  return {
    state: {
      ...EMPTY_ENVIRONMENT_THREAD_STATE,
      data: Option.some({
        ...v2Projection,
        turnItems: [item],
        visibleTurnItems: [
          {
            position: 0,
            visibility: "local",
            sourceThreadId: v2ThreadId,
            sourceItemId: item.id,
            item,
          },
        ],
      }),
    },
    sequence: 1,
    persisted: false,
  };
}

describe("createThreadRetention", () => {
  it("evicts the least recently inactive snapshot and protects active threads", () => {
    const retention = createThreadRetention(2);
    const evicted: string[] = [];
    const activate = (key: string) => retention.activate(key, () => evicted.push(key));
    const a = activate("a");
    const b = activate("b");
    a();
    b();
    const aAgain = activate("a");
    const c = activate("c");
    c();
    const d = activate("d");
    d();
    expect(evicted).toEqual(["b"]);
    aAgain();
    expect(evicted).toEqual(["b", "c"]);
  });

  it("evicts least-recently-used inactive entries when total bytes exceed maxBytes", () => {
    const retention = createThreadRetention<string>(10, { maxBytes: 1_000 });
    const evicted: string[] = [];
    const activate = (key: string, bytes: number) =>
      retention.activate(
        key,
        () => evicted.push(key),
        () => bytes,
      );

    const a = activate("a", 400);
    const b = activate("b", 400);
    const c = activate("c", 400);
    a();
    b();
    expect(evicted).toEqual([]);
    expect(retention.stats()).toMatchObject({ count: 2, bytes: 800, maxBytes: 1_000 });

    // Deactivating c pushes total to 1,200 > 1,000 -> evicts LRU ("a")
    c();
    expect(evicted).toEqual(["a"]);
    expect(retention.stats()).toMatchObject({ count: 2, bytes: 800 });

    // Single entry larger than entire maxBytes budget is evicted immediately on deactivate
    const giant = activate("giant", 1_500);
    giant();
    expect(evicted).toEqual(["a", "giant"]);
    expect(retention.stats()).toMatchObject({ count: 2, bytes: 800 });
  });

  it("reclaims inactive entries on idleReclaim down to targetBytes while protecting active entries", () => {
    const retention = createThreadRetention<string>(10, { maxBytes: 2_000 });
    const evicted: string[] = [];
    const activate = (key: string, bytes: number) =>
      retention.activate(
        key,
        () => evicted.push(key),
        () => bytes,
      );

    const a = activate("a", 400);
    const b = activate("b", 500);
    const active = activate("active", 600);
    a();
    b();

    const partial = retention.idleReclaim(500);
    expect(partial).toEqual({ evictedCount: 1, reclaimedBytes: 400 });
    expect(evicted).toEqual(["a"]);
    expect(retention.stats()).toMatchObject({ count: 1, bytes: 500 });

    const full = retention.idleReclaim(0);
    expect(full).toEqual({ evictedCount: 1, reclaimedBytes: 500 });
    expect(evicted).toEqual(["a", "b"]);
    expect(retention.stats()).toMatchObject({ count: 0, bytes: 0 });

    // Active thread was never evicted by idleReclaim
    active();
    expect(evicted).toEqual(["a", "b"]);
    expect(retention.stats()).toMatchObject({ count: 1, bytes: 600 });
  });

  it("ignores a stale deactivate callback after re-activation so active keys cannot be evicted", () => {
    const retention = createThreadRetention<string>(10, { maxBytes: 2_000 });
    const evicted: string[] = [];
    const deactivateFirst = retention.activate(
      "k",
      () => evicted.push("first"),
      () => 500,
    );
    const deactivateSecond = retention.activate(
      "k",
      () => evicted.push("second"),
      () => 500,
    );

    // Calling the stale first deactivate must be a no-op while the second activation is live
    deactivateFirst();
    expect(retention.stats()).toMatchObject({ count: 0, bytes: 0 });
    expect(retention.idleReclaim(0)).toEqual({ evictedCount: 0, reclaimedBytes: 0 });
    expect(evicted).toEqual([]);

    deactivateSecond();
    expect(retention.stats()).toMatchObject({ count: 1, bytes: 500 });
    expect(retention.idleReclaim(0)).toEqual({ evictedCount: 1, reclaimedBytes: 500 });
    expect(evicted).toEqual(["second"]);
  });
});

describe("createThreadResumeRetention", () => {
  it("counts inherited-only visibleTurnItems rows and file_change oldStr/newStr in byte estimates", () => {
    const inheritedFileChange: OrchestrationV2TurnItem = {
      id: TurnItemId.make("fc-inherited"),
      threadId: v2ThreadId,
      runId: RunId.make("run-1"),
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "completed",
      title: null,
      startedAt: v2Now,
      completedAt: v2Now,
      updatedAt: v2Now,
      type: "file_change",
      fileName: "big.ts",
      oldStr: "a".repeat(20_000),
      newStr: "b".repeat(20_000),
    };
    const inheritedOnlySnapshot: ThreadResumeSnapshot = {
      state: {
        ...EMPTY_ENVIRONMENT_THREAD_STATE,
        data: Option.some({
          ...v2Projection,
          turnItems: [],
          visibleTurnItems: [
            {
              position: 0,
              visibility: "inherited",
              sourceThreadId: v2ThreadId,
              sourceItemId: inheritedFileChange.id,
              item: inheritedFileChange,
            },
          ],
        }),
      },
      sequence: 1,
      persisted: false,
    };
    // 40_000 chars * 2 UTF-16 bytes = 80_000+ bytes
    expect(estimateThreadSnapshotBytes(inheritedOnlySnapshot)).toBeGreaterThanOrEqual(80_000);
  });
  it("exports desktop (48 MiB) and mobile (16 MiB) defaults and enforces byte-bounded LRU + idleReclaim", () => {
    expect(THREAD_SNAPSHOT_DESKTOP_MAX_BYTES).toBe(48 * 1024 * 1024);
    expect(THREAD_SNAPSHOT_MOBILE_MAX_BYTES).toBe(16 * 1024 * 1024);

    const snapA = makeSnapshotWithTextBytes(5_000); // ~10 KiB UTF-16
    const snapB = makeSnapshotWithTextBytes(5_000);
    const snapC = makeSnapshotWithTextBytes(5_000);
    const bytesPerSnap = estimateThreadSnapshotBytes(snapA);
    expect(bytesPerSnap).toBeGreaterThanOrEqual(10_000);

    const budget = Math.floor(bytesPerSnap * 2.2);
    const retention = createThreadResumeRetention({ limit: 10, maxBytes: budget });
    const registry = {};
    const resumeA: ThreadResumeCache = { snapshot: snapA, owner: undefined };
    const resumeB: ThreadResumeCache = { snapshot: snapB, owner: undefined };
    const resumeC: ThreadResumeCache = { snapshot: snapC, owner: undefined };

    const deactivateA = retention.activate(registry, resumeA);
    const deactivateB = retention.activate(registry, resumeB);
    const deactivateC = retention.activate(registry, resumeC);

    deactivateA();
    deactivateB();
    expect(resumeA.snapshot).toBeDefined();
    expect(resumeB.snapshot).toBeDefined();

    // 3rd snapshot exceeds 2.2x byte budget -> evicts LRU resumeA even though count (3) <= limit (10)
    deactivateC();
    expect(resumeA.snapshot).toBeUndefined();
    expect(resumeB.snapshot).toBeDefined();
    expect(resumeC.snapshot).toBeDefined();

    const reclaimed = retention.idleReclaim(registry, 0);
    expect(reclaimed.evictedCount).toBe(2);
    expect(resumeB.snapshot).toBeUndefined();
    expect(resumeC.snapshot).toBeUndefined();
  });
});
