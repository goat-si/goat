import { describe, expect, it, vi } from "vite-plus/test";

import {
  WATCH_CONTEXT_MAX_BYTES,
  assertWatchContextByteLimit,
  encodeWatchApplicationContext,
  utf8ByteLength,
  type WatchActivityItem,
} from "./watchPayload";
import {
  WatchApprovalClosedError,
  createWatchApprovalReplyHook,
  type WatchApprovalReply,
} from "./watchApprovalHook";
import { createWatchCompanionBridge } from "./watchCompanionBridge";

function makeItem(overrides: Partial<WatchActivityItem> = {}): WatchActivityItem {
  return {
    environmentId: "env-1",
    threadId: "thread-1",
    title: "Implement Watch bridge",
    project: "goat",
    phase: "running",
    status: "Working",
    ...overrides,
  };
}

function makeReply(overrides: Partial<WatchApprovalReply> = {}): WatchApprovalReply {
  return {
    v: 1,
    approvalId: "apr-1",
    actionToken: "tok-idempotent-123",
    decision: "approve",
    environmentId: "env-1",
    threadId: "thread-1",
    nonce: "nonce-1",
    issuedAtMs: 1_700_000_000_000,
    ...overrides,
  };
}

describe("watchPayload (<= 4 KiB WCSession applicationContext)", () => {
  it("encodes compact snapshots under 4096 UTF-8 bytes", () => {
    const encoded = encodeWatchApplicationContext({
      updatedAtMs: 1_700_000_000_000,
      activeCount: 1,
      pendingApprovalCount: 1,
      items: [makeItem({ phase: "waiting_for_approval", status: "Approval", approvalId: "apr-1" })],
    });
    expect(encoded.byteLength).toBeLessThanOrEqual(WATCH_CONTEXT_MAX_BYTES);
    expect(utf8ByteLength(encoded.json)).toBe(encoded.byteLength);
    expect(encoded.truncated).toBe(false);
  });

  it("compacts oversized multi-byte UTF-8 payloads to <= 4096 bytes while prioritizing approvals", () => {
    const hugeItems: Array<WatchActivityItem> = [];
    for (let index = 0; index < 40; index++) {
      hugeItems.push(
        makeItem({
          threadId: `thread-run-${index}`,
          title: `긴 한국어 스레드 제목 테스트 ${index} `.repeat(12),
          project: `프로젝트-${index}`,
          phase: "running",
          status: "작업 중",
        }),
      );
    }
    hugeItems.push(
      makeItem({
        threadId: "thread-approval-urgent",
        title: "프로덕션 배포 승인 요청",
        project: "goat",
        phase: "waiting_for_approval",
        status: "Approval",
        approvalId: "apr-urgent-1",
        actionToken: "tok-urgent-1",
      }),
    );

    const encoded = encodeWatchApplicationContext({
      updatedAtMs: 1_700_000_000_000,
      activeCount: 41,
      pendingApprovalCount: 1,
      items: hugeItems,
    });

    expect(encoded.byteLength).toBeLessThanOrEqual(WATCH_CONTEXT_MAX_BYTES);
    expect(utf8ByteLength(encoded.json)).toBeLessThanOrEqual(WATCH_CONTEXT_MAX_BYTES);
    expect(encoded.truncated).toBe(true);
    expect(encoded.context.items[0]?.threadId).toBe("thread-approval-urgent");
    expect(encoded.context.items[0]?.approvalId).toBe("apr-urgent-1");
  });

  it("rejects raw payloads larger than 4096 UTF-8 bytes in assertWatchContextByteLimit", () => {
    const oversized = JSON.stringify({ v: 1, data: "가".repeat(2000) });
    expect(utf8ByteLength(oversized)).toBeGreaterThan(WATCH_CONTEXT_MAX_BYTES);
    expect(() => assertWatchContextByteLimit(oversized)).toThrow(/4096/);
  });
});

describe("watchApprovalHook (idempotent transferUserInfo approval replies)", () => {
  it("executes handler exactly once for duplicate or concurrent redeliveries of the same token", async () => {
    let nowMs = 1_700_000_005_000;
    let resolveHandler: (() => void) | null = null;
    const handler = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveHandler = resolve;
        }),
    );
    const hook = createWatchApprovalReplyHook({
      now: () => nowMs,
      onApprovalDecision: handler,
    });

    // Two concurrent deliveries of the same actionToken race while in-flight.
    const first = hook.handleReply(makeReply());
    const second = hook.handleReply(makeReply());
    await Promise.resolve();
    expect(handler).toHaveBeenCalledTimes(1);

    resolveHandler!();
    const [r1, r2] = await Promise.all([first, second]);
    expect(r1.status).toBe("applied");
    expect(r2.status).toBe("duplicate");

    // Subsequent redelivery from WCSession.transferUserInfo is also ignored.
    const r3 = await hook.handleReply(makeReply());
    expect(r3.status).toBe("duplicate");
    expect(handler).toHaveBeenCalledTimes(1);

    // Same actionToken with a different nonce is STILL deduplicated (at-most-once per actionToken).
    const r4 = await hook.handleReply(makeReply({ nonce: "nonce-different" }));
    expect(r4.status).toBe("duplicate");
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("propagates failure (never false duplicate ACK) to concurrent waiters when in-flight handler fails", async () => {
    const nowMs = 1_700_000_005_000;
    let rejectHandler: ((err: Error) => void) | null = null;
    const handler = vi.fn(
      () =>
        new Promise<void>((_resolve, reject) => {
          rejectHandler = reject;
        }),
    );
    const hook = createWatchApprovalReplyHook({
      now: () => nowMs,
      onApprovalDecision: handler,
    });

    const first = hook.handleReply(makeReply({ actionToken: "tok-inflight-fail" }));
    const concurrent = hook.handleReply(
      makeReply({ actionToken: "tok-inflight-fail", nonce: "nonce-2" }),
    );
    await Promise.resolve();
    expect(handler).toHaveBeenCalledTimes(1);

    rejectHandler!(new Error("host disconnected"));
    const [r1, r2] = await Promise.all([first, concurrent]);
    expect(r1.status).toBe("failed");
    expect(r2.status).toBe("failed");
    expect(hook.hasApplied("tok-inflight-fail")).toBe(false);
  });

  it("allows retry to succeed after a synchronous throw in onApprovalDecision", async () => {
    const nowMs = 1_700_000_005_000;
    let attempts = 0;
    const handler = vi.fn(() => {
      attempts += 1;
      if (attempts === 1) {
        throw new Error("synchronous transport error");
      }
      return Promise.resolve();
    });
    const hook = createWatchApprovalReplyHook({
      now: () => nowMs,
      onApprovalDecision: handler,
    });

    const first = await hook.handleReply(makeReply({ actionToken: "tok-sync-throw" }));
    expect(first.status).toBe("failed");
    expect(hook.hasApplied("tok-sync-throw")).toBe(false);

    const retried = await hook.handleReply(makeReply({ actionToken: "tok-sync-throw" }));
    expect(retried.status).toBe("applied");
    expect(hook.hasApplied("tok-sync-throw")).toBe(true);
    expect(handler).toHaveBeenCalledTimes(2);
  });

  it("rejects expired or malformed replies and allows retry after transient handler failure", async () => {
    let nowMs = 1_700_000_005_000;
    const handler = vi
      .fn<() => Promise<void>>()
      .mockRejectedValueOnce(new Error("socket offline"))
      .mockResolvedValueOnce(undefined);
    const hook = createWatchApprovalReplyHook({
      now: () => nowMs,
      maxTokenAgeMs: 60_000,
      onApprovalDecision: handler,
    });

    expect((await hook.handleReply({ invalid: true })).status).toBe("rejected_invalid");
    expect(
      (await hook.handleReply(makeReply({ issuedAtMs: nowMs - 120_000 }))).status,
    ).toBe("rejected_expired");

    const failed = await hook.handleReply(makeReply({ actionToken: "tok-retry-1" }));
    expect(failed.status).toBe("failed");

    const retried = await hook.handleReply(makeReply({ actionToken: "tok-retry-1" }));
    expect(retried.status).toBe("applied");
    expect(handler).toHaveBeenCalledTimes(2);
  });

  it("settles a reply another device answered first as closed, and a redelivery as a duplicate (first reply wins)", async () => {
    const handler = vi.fn(() => Promise.reject(new WatchApprovalClosedError()));
    const hook = createWatchApprovalReplyHook({
      now: () => 1_700_000_005_000,
      onApprovalDecision: handler,
    });
    const first = await hook.handleReply(makeReply({ actionToken: "tok-closed" }));
    expect(first).toEqual({ status: "closed", approvalId: "apr-1" });
    const again = await hook.handleReply(makeReply({ actionToken: "tok-closed" }));
    expect(again.status).toBe("duplicate");
    expect(handler).toHaveBeenCalledOnce();
  });
});

describe("watchCompanionBridge", () => {
  it("pushes capped context when paired, skips when unpaired, and routes native approval replies", async () => {
    let nowMs = 1_700_000_000_000;
    let paired = false;
    const listenerHolder: { replyListener: ((raw: unknown) => void) | null } = {
      replyListener: null,
    };
    const pushed: Array<string> = [];
    const decisions: Array<WatchApprovalReply> = [];
    const acks: Array<{ readonly replyId: string; readonly accepted: boolean; readonly status: string }> = [];
    const timers = new Map<number, { readonly atMs: number; readonly fn: () => void }>();
    let nextTimerId = 1;
    const advance = (ms: number) => {
      const target = nowMs + ms;
      while (true) {
        let earliestId: number | null = null;
        let earliestAt = Infinity;
        for (const [id, entry] of timers) {
          if (entry.atMs <= target && entry.atMs < earliestAt) {
            earliestAt = entry.atMs;
            earliestId = id;
          }
        }
        if (earliestId === null) break;
        const entry = timers.get(earliestId)!;
        timers.delete(earliestId);
        nowMs = entry.atMs;
        entry.fn();
      }
      nowMs = target;
    };

    const bridge = createWatchCompanionBridge({
      now: () => nowMs,
      timers: {
        setTimeout: (fn, ms) => {
          const id = nextTimerId++;
          timers.set(id, { atMs: nowMs + ms, fn });
          return id;
        },
        clearTimeout: (handle) => {
          timers.delete(handle as number);
        },
      },
      nativeBridge: {
        isSupported: () => true,
        getSessionState: async () => ({
          supported: true,
          paired,
          watchAppInstalled: paired,
          reachable: paired,
        }),
        updateApplicationContext: async (json) => {
          pushed.push(json);
          return true;
        },
        acknowledgeApprovalReply: async (replyId, accepted, status) => {
          acks.push({ replyId, accepted, status });
          return true;
        },
        addApprovalReplyListener: (listener) => {
          listenerHolder.replyListener = listener;
          return () => {
            listenerHolder.replyListener = null;
          };
        },
      },
      onApprovalDecision: async (reply) => {
        if (reply.actionToken === "tok-fail") {
          throw new Error("host offline");
        }
        decisions.push(reply);
      },
    });

    // Unpaired -> skipped.
    const skipped = await bridge.syncSnapshot({
      updatedAtMs: nowMs,
      activeCount: 1,
      pendingApprovalCount: 0,
      items: [makeItem()],
    });
    expect(skipped).toBe(false);
    expect(pushed).toHaveLength(0);

    // Paired -> pushes <= 4 KiB context.
    paired = true;
    const sent = await bridge.syncSnapshot({
      updatedAtMs: nowMs,
      activeCount: 1,
      pendingApprovalCount: 1,
      items: [makeItem({ phase: "waiting_for_approval", status: "Approval", approvalId: "apr-1" })],
    });
    expect(sent).toBe(true);
    expect(pushed).toHaveLength(1);
    expect(utf8ByteLength(pushed[0]!)).toBeLessThanOrEqual(WATCH_CONTEXT_MAX_BYTES);

    // Routine update inside throttle window is queued (not dropped) and flushes after interval.
    nowMs += 1_000;
    const queued = await bridge.syncSnapshot({
      updatedAtMs: nowMs,
      activeCount: 1,
      pendingApprovalCount: 0,
      items: [makeItem({ phase: "running", status: "Step 2" })],
    });
    expect(queued).toBe(false);
    expect(pushed).toHaveLength(1);
    advance(4_000);
    await Promise.resolve();
    await Promise.resolve();
    expect(pushed).toHaveLength(2);
    expect(pushed[1]).toContain("Step 2");

    // Incoming replies settle native ACK with actual JS outcome (accepted true on applied/duplicate, false on failed).
    const unsubscribe = bridge.startListening();
    listenerHolder.replyListener?.({ ...makeReply(), replyId: "r-1" });
    listenerHolder.replyListener?.({ ...makeReply({ nonce: "nonce-2" }), replyId: "r-2" });
    listenerHolder.replyListener?.({ ...makeReply({ actionToken: "tok-fail" }), replyId: "r-3" });
    for (let tick = 0; tick < 6; tick++) {
      await Promise.resolve();
    }
    expect(decisions).toHaveLength(1);
    expect(acks).toHaveLength(3);
    expect(acks).toEqual(
      expect.arrayContaining([
        { replyId: "r-1", accepted: true, status: "applied" },
        { replyId: "r-2", accepted: true, status: "duplicate" },
        { replyId: "r-3", accepted: false, status: "failed" },
      ]),
    );

    unsubscribe();
    bridge.dispose();
  });
});
