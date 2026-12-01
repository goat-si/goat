import { describe, expect, it } from "vitest";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, CommandBody, CommandResult, HostFrame } from "./wire.ts";
import {
  MEMORY_FILES_BUDGET_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_SYNC_QUEUE_CAP_BYTES,
  memoryCompact,
  memoryForget,
  memoryListFiles,
  memoryReadFile,
  memoryRebuildIndex,
  memorySearch,
  memorySyncNow,
  memoryWriteFile,
  parseMemoryStatus,
  updateMemorySettings,
  watchMemoryStatus,
  type MemoryClientLike,
  type MemoryStatus,
  type MemoryStatusFeed,
} from "./memory.ts";

class StubTransport implements Transport {
  state: ConnectionState;
  readonly sent: unknown[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();

  constructor(initialState: ConnectionState = "open") {
    this.state = initialState;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame as unknown);
  }

  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  onState(cb: (state: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  close(): void {
    this.setState("closed");
  }

  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of this.stateCbs) cb(next);
  }

  emitRawFrame(frame: unknown): void {
    for (const cb of this.frameCbs) cb(frame as unknown as HostFrame);
  }
}

function sampleRawStatus(): MemoryStatus {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "macbook-pro",
    files: {
      count: 10,
      bytes: 12 * 1024 * 1024,
      targetBytes: MEMORY_FILES_TARGET_BYTES,
      budgetBytes: MEMORY_FILES_BUDGET_BYTES,
    },
    history: {
      bytes: 2 * 1024 * 1024,
      capBytes: 16 * 1024 * 1024,
    },
    index: {
      state: "ready",
      bytes: 1_500_000,
      rows: 96,
      progress: null,
    },
    journal: {
      bytes: 512 * 1024,
      targetBytes: 16 * 1024 * 1024,
      capBytes: MEMORY_SYNC_QUEUE_CAP_BYTES,
      pendingOps: 0,
      oldestUnackedAt: null,
      snapshotNeeded: false,
      inboxOps: 0,
      inboxBytes: 0,
    },
    peers: [
      {
        nodeId: "node-1",
        deviceId: "mac-studio",
        name: "Mac Studio",
        state: "in_sync",
        lastSyncAt: "2026-12-01T14:00:00Z",
        behindOps: 0,
        aheadOps: 0,
        lastError: null,
      },
    ],
    conflicts: 0,
    lastGcAt: "2026-11-30T10:00:00Z",
    lastIndexBuildAt: "2026-12-01T13:55:00Z",
  };
}

function makeStubClient(
  handler: (body: Record<string, unknown>) => CommandResult | Promise<CommandResult>,
): { readonly client: MemoryClientLike; readonly sent: Record<string, unknown>[] } {
  const sent: Record<string, unknown>[] = [];
  const client: MemoryClientLike = {
    async command(body: CommandBody): Promise<CommandResult> {
      const record = body as unknown as Record<string, unknown>;
      sent.push(record);
      return await handler(record);
    },
  };
  return { client, sent };
}

function okResult(value: unknown): CommandResult {
  return {
    type: "command_result",
    reqId: "req-1",
    ok: true,
    value: value as unknown as NonNullable<CommandResult["value"]>,
  };
}

function errResult(
  code: string,
  reason: string,
  message: string,
  extra?: { readonly value?: unknown; readonly details?: unknown },
): CommandResult {
  return {
    type: "command_result",
    reqId: "req-1",
    ok: false,
    ...(extra?.value !== undefined
      ? { value: extra.value as unknown as NonNullable<CommandResult["value"]> }
      : {}),
    error: {
      code: code as unknown as NonNullable<CommandResult["error"]>["code"],
      reason,
      message,
      retryable: false,
      ...(extra?.details !== undefined
        ? {
            details: extra.details as unknown as NonNullable<
              NonNullable<CommandResult["error"]>["details"]
            >,
          }
        : {}),
    },
  };
}

describe("parseMemoryStatus", () => {
  it("parses a complete MemoryStatus payload", () => {
    const raw = sampleRawStatus();
    const parsed = parseMemoryStatus(raw);
    expect(parsed).toEqual(raw);
  });

  it("fills defaults for omitted optional fields", () => {
    const parsed = parseMemoryStatus({
      enabled: true,
      syncEnabled: false,
      deviceId: "dev-1",
      files: { count: 3, bytes: 2048 },
      history: { bytes: 1024, capBytes: 8192 },
      index: { state: "building", bytes: 512, rows: 12, progress: { done: 4, total: 10 } },
      journal: { bytes: 256, snapshotNeeded: false },
    });
    expect(parsed).not.toBeNull();
    expect(parsed?.files.targetBytes).toBe(MEMORY_FILES_TARGET_BYTES);
    expect(parsed?.files.budgetBytes).toBe(MEMORY_FILES_BUDGET_BYTES);
    expect(parsed?.journal.capBytes).toBe(MEMORY_SYNC_QUEUE_CAP_BYTES);
    expect(parsed?.journal.pendingOps).toBe(0);
    expect(parsed?.peers).toEqual([]);
    expect(parsed?.conflicts).toBe(0);
    expect(parsed?.index.progress).toEqual({ done: 4, total: 10 });
  });

  it("rejects malformed frames without crashing", () => {
    expect(parseMemoryStatus(null)).toBeNull();
    expect(parseMemoryStatus("not-an-object")).toBeNull();
    expect(parseMemoryStatus({ enabled: "yes" })).toBeNull();
    expect(
      parseMemoryStatus({
        ...sampleRawStatus(),
        index: { state: "corrupt", bytes: 0, rows: 0 },
      }),
    ).toBeNull();
    expect(
      parseMemoryStatus({
        ...sampleRawStatus(),
        peers: [{ nodeId: "n1", deviceId: "d1", name: "Bad", state: "unknown_state" }],
      }),
    ).toBeNull();
    expect(
      parseMemoryStatus({
        ...sampleRawStatus(),
        files: { count: -1, bytes: 10 },
      }),
    ).toBeNull();
  });
});

describe("watchMemoryStatus", () => {
  it("reports unavailable immediately when transport is null or undefined", () => {
    const feeds: MemoryStatusFeed[] = [];
    const stop = watchMemoryStatus(null, (feed) => feeds.push(feed));
    expect(feeds).toEqual([
      {
        state: "unavailable",
        status: null,
        message: "Memory is not available on this host yet.",
      },
    ]);
    stop();
  });

  it("subscribes on open, preserves status across disconnect, resubscribes on reconnect, and unsubscribes on cleanup", () => {
    const transport = new StubTransport("open");
    const feeds: MemoryStatusFeed[] = [];
    const stop = watchMemoryStatus(transport, (feed) => feeds.push(feed));

    expect(feeds[0]).toEqual({ state: "loading", status: null, message: null });
    expect(transport.sent).toHaveLength(1);
    const firstSub = transport.sent[0] as { type: string; subId: string };
    expect(firstSub.type).toBe("subscribe_memory");

    // Stale subId frame is ignored.
    transport.emitRawFrame({
      type: "memory_status",
      subId: "other-sub",
      status: sampleRawStatus(),
    });
    expect(feeds).toHaveLength(1);

    // Matching subId publishes ready.
    const status = sampleRawStatus();
    transport.emitRawFrame({
      type: "memory_status",
      subId: firstSub.subId,
      status,
    });
    expect(feeds.at(-1)).toEqual({ state: "ready", status, message: null });

    // Brief disconnect preserves lastStatus.
    transport.setState("closed");
    expect(feeds.at(-1)).toEqual({
      state: "disconnected",
      status,
      message: "Disconnected from host.",
    });

    // Reconnect allocates a fresh subId and sends a new subscribe_memory frame.
    transport.setState("open");
    expect(transport.sent).toHaveLength(2);
    const secondSub = transport.sent[1] as { type: string; subId: string };
    expect(secondSub.type).toBe("subscribe_memory");
    expect(secondSub.subId).not.toBe(firstSub.subId);

    const updated = { ...status, conflicts: 2 };
    transport.emitRawFrame({
      type: "memory_status",
      subId: secondSub.subId,
      status: updated,
    });
    expect(feeds.at(-1)).toEqual({ state: "ready", status: updated, message: null });

    stop();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: secondSub.subId });
  });

  it("treats older-host subscription refusal cleanly as unavailable and does not unsubscribe", () => {
    const transport = new StubTransport("open");
    const feeds: MemoryStatusFeed[] = [];
    const stop = watchMemoryStatus(transport, (feed) => feeds.push(feed));
    const sub = transport.sent[0] as { type: string; subId: string };

    transport.emitRawFrame({
      type: "error",
      subId: sub.subId,
      code: "not_available",
      message: "Memory feed not supported on this host",
    });

    expect(feeds.at(-1)).toEqual({
      state: "unavailable",
      status: null,
      message: "Memory feed not supported on this host",
    });

    stop();
    // Refused subscription cleared subId, so no unsubscribe frame is sent.
    expect(transport.sent).toHaveLength(1);
  });
});

describe("memory command helpers", () => {
  it("lists and reads files supporting both flat and wrapped response shapes", async () => {
    const listFlat = makeStubClient(() =>
      okResult({
        files: [
          {
            path: "USER.md",
            bytes: 420,
            revision: "rev-1",
            updatedAt: "2026-12-01T14:00:00Z",
            updatedBy: "MacBook Pro",
          },
        ],
        truncated: false,
      }),
    );
    const listRes = await memoryListFiles(listFlat.client, { prefix: "USER" });
    expect(listFlat.sent[0]).toEqual({ type: "memory_list_files", prefix: "USER" });
    expect(listRes).toEqual({
      ok: true,
      value: {
        files: [
          {
            path: "USER.md",
            bytes: 420,
            revision: "rev-1",
            updatedAt: "2026-12-01T14:00:00Z",
            updatedBy: "MacBook Pro",
          },
        ],
        truncated: false,
      },
    });

    const readWrapped = makeStubClient(() =>
      okResult({
        memoryReadFile: {
          path: "USER.md",
          content: "# User",
          revision: "rev-1",
          updatedAt: "2026-12-01T14:00:00Z",
          updatedBy: "MacBook Pro",
          history: [
            {
              id: "h1",
              revision: "rev-1",
              updatedAt: "2026-12-01T14:00:00Z",
              updatedBy: "MacBook Pro",
              summary: "Created",
              lineText: "2026-12-01: Created",
            },
          ],
          truncated: false,
        },
      }),
    );
    const readRes = await memoryReadFile(readWrapped.client, { path: "USER.md", history: true });
    expect(readWrapped.sent[0]).toEqual({
      type: "memory_read_file",
      path: "USER.md",
      history: true,
    });
    expect(readRes.ok).toBe(true);
    if (readRes.ok) {
      expect(readRes.value.history).toHaveLength(1);
      expect(readRes.value.history?.[0]?.lineText).toBe("2026-12-01: Created");
    }
  });

  it("handles write ok, conflict (value & error envelope), shrink confirmation, budget_full, and too_large", async () => {
    const okWrite = makeStubClient(() => okResult({ status: "ok", revision: "rev-2" }));
    expect(
      await memoryWriteFile(okWrite.client, {
        path: "USER.md",
        baseRevision: "rev-1",
        content: "# Updated",
      }),
    ).toEqual({ ok: true, value: { status: "ok", revision: "rev-2" } });

    const conflictInValue = makeStubClient(() =>
      okResult({
        memoryWriteFile: {
          status: "conflict",
          currentRevision: "rev-3",
          currentContent: "# Remote version",
          currentUpdatedBy: "Mac Studio",
          currentUpdatedAt: "2026-12-01T14:05:00Z",
        },
      }),
    );
    expect(
      await memoryWriteFile(conflictInValue.client, {
        path: "USER.md",
        baseRevision: "rev-1",
        content: "# Local",
      }),
    ).toEqual({
      ok: true,
      value: {
        status: "conflict",
        currentRevision: "rev-3",
        currentContent: "# Remote version",
        currentUpdatedBy: "Mac Studio",
        currentUpdatedAt: "2026-12-01T14:05:00Z",
      },
    });

    const conflictInError = makeStubClient(() =>
      errResult("conflict", "revision_mismatch", "Conflict", {
        value: {
          currentRevision: "rev-4",
          currentContent: "# Newer",
          currentUpdatedBy: "iPhone",
        },
      }),
    );
    expect(
      await memoryWriteFile(conflictInError.client, {
        path: "USER.md",
        baseRevision: "rev-1",
        content: "# Local",
      }),
    ).toEqual({
      ok: true,
      value: {
        status: "conflict",
        currentRevision: "rev-4",
        currentContent: "# Newer",
        currentUpdatedBy: "iPhone",
      },
    });

    const shrinkInError = makeStubClient(() =>
      errResult("failed_precondition", "shrink_confirmation_required", "Confirm shrink", {
        details: { previousBytes: 800, nextBytes: 120 },
      }),
    );
    expect(
      await memoryWriteFile(shrinkInError.client, {
        path: "USER.md",
        baseRevision: "rev-4",
        content: "short",
      }),
    ).toEqual({
      ok: true,
      value: {
        status: "shrink_confirmation_required",
        previousBytes: 800,
        nextBytes: 120,
      },
    });

    const budgetFull = makeStubClient(() =>
      errResult("failed_precondition", "budget_full", "Memory is full."),
    );
    expect(
      await memoryWriteFile(budgetFull.client, {
        path: "projects/new.md",
        baseRevision: "",
        content: "data",
      }),
    ).toEqual({ ok: false, kind: "budget_full", message: "Memory is full." });

    const tooLarge = makeStubClient(() =>
      errResult("invalid_request", "file_too_large", "Too large"),
    );
    expect(
      await memoryWriteFile(tooLarge.client, {
        path: "USER.md",
        baseRevision: "rev-1",
        content: "x".repeat(9000),
      }),
    ).toEqual({ ok: false, kind: "too_large", message: "Too large" });
  });

  it("handles search, forget, sync, compact, rebuild, and update_settings commands", async () => {
    const searchStub = makeStubClient(() =>
      okResult({
        memorySearch: {
          hits: [{ path: "USER.md", snippet: "Mac Studio", heading: "User", line: 4, score: 0.9 }],
          incomplete: true,
          incompleteReasons: ["index_building"],
          nextCursor: "10",
          relatedThreads: [{ threadId: "t-1", title: "Review", snippet: "Notes" }],
        },
      }),
    );
    const searchRes = await memorySearch(searchStub.client, {
      query: "Mac Studio",
      limit: 10,
      cursor: "0",
    });
    expect(searchStub.sent[0]).toEqual({
      type: "memory_search",
      query: "Mac Studio",
      limit: 10,
      cursor: "0",
    });
    expect(searchRes).toEqual({
      ok: true,
      value: {
        hits: [{ path: "USER.md", snippet: "Mac Studio", heading: "User", line: 4, score: 0.9 }],
        incomplete: true,
        incompleteReasons: ["index_building"],
        nextCursor: "10",
        relatedThreads: [{ threadId: "t-1", title: "Review", snippet: "Notes" }],
      },
    });

    const forgetStub = makeStubClient(() => okResult({ forgottenId: "f-1", removed: 2 }));
    expect(await memoryForget(forgetStub.client, { kind: "query", query: "stale" })).toEqual({
      ok: true,
      value: { forgottenId: "f-1", removed: 2 },
    });

    const syncStub = makeStubClient(() => okResult({ started: true }));
    expect(await memorySyncNow(syncStub.client)).toEqual({ ok: true, value: { started: true } });

    const compactStub = makeStubClient(() => okResult({ memoryCompact: { freedBytes: 4096 } }));
    expect(await memoryCompact(compactStub.client)).toEqual({
      ok: true,
      value: { freedBytes: 4096 },
    });

    const rebuildStub = makeStubClient(() => okResult({ started: true }));
    expect(await memoryRebuildIndex(rebuildStub.client)).toEqual({
      ok: true,
      value: { started: true },
    });

    const settingsStub = makeStubClient(() => okResult({}));
    expect(
      await updateMemorySettings(settingsStub.client, {
        memoryEnabled: false,
        memorySyncEnabled: true,
      }),
    ).toEqual({ ok: true, value: undefined });
    expect(settingsStub.sent[0]).toEqual({
      type: "update_settings",
      memoryEnabled: false,
      memorySyncEnabled: true,
    });
  });

  it("maps older-host unsupported command errors to kind: unavailable", async () => {
    const reasons = [
      ["unavailable", "not_available"],
      ["invalid_request", "unknown_command"],
      ["invalid_request", "fake_host_unsupported"],
      ["invalid_request", "invalid_frame"],
    ] as const;

    for (const [code, reason] of reasons) {
      const stub = makeStubClient(() => errResult(code, reason, "Not supported"));
      const res = await memoryListFiles(stub.client);
      expect(res).toEqual({ ok: false, kind: "unavailable", message: "Not supported" });
    }
  });

  it("handles real-host unscoped bad_frame for subscribe_memory, bounded no-reply timeout, and host_status memory=false", async () => {
    // 1. Unscoped bad_frame without subId (matches crates/goat2-host/src/ws/mod.rs:721)
    const transport1 = new StubTransport("open");
    const feeds1: MemoryStatusFeed[] = [];
    const stop1 = watchMemoryStatus(transport1, (f) => feeds1.push(f));
    expect(feeds1.map((f) => f.state)).toEqual(["loading"]);
    transport1.emitRawFrame({
      type: "error",
      code: "bad_frame",
      message: "not a valid subscribe_memory frame",
    });
    expect(feeds1.at(-1)?.state).toBe("unavailable");
    stop1();

    // 2. Bounded timeout when host never replies
    const transport2 = new StubTransport("open");
    const feeds2: MemoryStatusFeed[] = [];
    const stop2 = watchMemoryStatus(transport2, (f) => feeds2.push(f), { timeoutMs: 20 });
    expect(feeds2.at(-1)?.state).toBe("loading");
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(feeds2.at(-1)?.state).toBe("unavailable");
    stop2();

    // 3. Explicit host_status memory capability off
    const transport3 = new StubTransport("open");
    const feeds3: MemoryStatusFeed[] = [];
    const stop3 = watchMemoryStatus(transport3, (f) => feeds3.push(f));
    transport3.emitRawFrame({ type: "host_status", subId: "host-status-1", memory: false });
    expect(feeds3.at(-1)?.state).toBe("unavailable");
    stop3();
  });

  it("fast-fails memory_* commands on unscoped bad_frame instead of waiting for command timeout", async () => {
    const transport = new StubTransport("open");
    const hangingClient: MemoryClientLike = {
      command: () => new Promise<CommandResult>(() => {}),
    };
    const promise = memoryListFiles(hangingClient, undefined, transport);
    transport.emitRawFrame({
      type: "error",
      code: "bad_frame",
      message: "not a valid memory_list_files frame",
    });
    const outcome = await promise;
    expect(outcome).toEqual({
      ok: false,
      kind: "unavailable",
      message: "Memory is not available on this host yet.",
    });
  });
});
