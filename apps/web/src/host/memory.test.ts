import { describe, expect, it } from "vitest";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, CommandBody, CommandResult, HostFrame } from "./wire.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  memoryCompact,
  memoryForget,
  memoryListFiles,
  memoryReadFile,
  memoryRebuildIndex,
  memorySearch,
  memorySyncNow,
  memoryWriteFile,
  updateMemorySettings,
  watchMemoryStatus,
  type MemoryClientLike,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemoryStatusFeed,
  type MemoryStatusSnapshot,
} from "./memory.ts";

class StubTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();

  constructor(initialState: ConnectionState = "open") {
    this.state = initialState;
  }

  send(frame: ClientFrame): void {
    this.sent.push(frame);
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

  emitFrame(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
}

function sampleStatus(overrides?: Partial<MemoryStatusSnapshot>): MemoryStatusSnapshot {
  return {
    enabled: true,
    syncEnabled: true,
    deviceId: "dev-mac-studio",
    fileCount: 12,
    conflictCount: 0,
    tombstoneCount: 1,
    indexState: "ready",
    budget: {
      filesBytes: 16_384,
      filesTargetBytes: MEMORY_FILES_TARGET_BYTES,
      filesHardBytes: MEMORY_FILES_HARD_BYTES,
      historyBytes: 4096,
      indexBytes: 65_536,
      syncJournalBytes: 8192,
      syncJournalTargetBytes: MEMORY_SYNC_JOURNAL_TARGET_BYTES,
      syncJournalHardBytes: MEMORY_SYNC_JOURNAL_HARD_BYTES,
      inboxOps: 0,
      inboxBytes: 0,
      overTarget: false,
      overHardCap: false,
    },
    sync: {
      enabled: true,
      protocolVersion: 1,
      localSeq: 42,
      journalOps: 42,
      journalBytes: 8192,
      inboxOps: 0,
      snapshotNeeded: false,
      peers: [
        {
          deviceId: "dev-mbp",
          nodeId: "node-mbp",
          name: "MacBook Pro",
          state: "caught_up",
          lastSeenAt: "2026-12-01T12:10:00Z",
          lastSyncedAt: "2026-12-01T12:09:58Z",
          pendingOps: 0,
          snapshotNeeded: false,
        },
      ],
    },
    updatedAt: "2026-12-01T12:10:00Z",
    ...overrides,
  };
}

function makeStubClient(
  handler: (body: CommandBody) => CommandResult | Promise<CommandResult>,
): { readonly client: MemoryClientLike; readonly sent: CommandBody[] } {
  const sent: CommandBody[] = [];
  const client: MemoryClientLike = {
    async command<T extends CommandBody>(body: T): Promise<CommandResult> {
      sent.push(body);
      return await handler(body);
    },
  };
  return { client, sent };
}

function okResult(value: NonNullable<CommandResult["value"]>): CommandResult {
  return {
    type: "command_result",
    reqId: "req-1",
    ok: true,
    value,
  };
}

function errResult(
  code: NonNullable<CommandResult["error"]>["code"],
  reason: string,
  message: string,
  details?: NonNullable<CommandResult["error"]>["details"],
): CommandResult {
  return {
    type: "command_result",
    reqId: "req-1",
    ok: false,
    error: {
      code,
      reason,
      message,
      retryable: false,
      ...(details !== undefined ? { details } : {}),
    },
  };
}

describe("watchMemoryStatus and HostClient.watchMemoryStatus", () => {
  it("subscribes with exact subscribe_memory frame, receives memory_status updates, handles reconnect, and unsubscribes", () => {
    const transport = new StubTransport("open");
    const feeds: MemoryStatusFeed[] = [];
    const unsub = watchMemoryStatus(transport, (feed) => feeds.push(feed));

    expect(feeds[0]?.state).toBe("loading");
    const firstSub = transport.sent[0];
    expect(firstSub?.type).toBe("subscribe_memory");
    if (firstSub?.type !== "subscribe_memory") throw new Error("Expected subscribe_memory");

    transport.emitFrame({
      type: "memory_status",
      subId: firstSub.subId,
      status: sampleStatus(),
    });
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.deviceId).toBe("dev-mac-studio");
    expect(feeds.at(-1)?.status?.sync.peers[0]?.state).toBe("caught_up");

    // Live delta push updates snapshot cleanly.
    transport.emitFrame({
      type: "memory_status",
      subId: firstSub.subId,
      status: sampleStatus({ conflictCount: 2, indexState: "building" }),
    });
    expect(feeds.at(-1)?.status?.conflictCount).toBe(2);
    expect(feeds.at(-1)?.status?.indexState).toBe("building");

    // Disconnect keeps last snapshot and switches to disconnected state.
    transport.setState("closed");
    expect(feeds.at(-1)?.state).toBe("disconnected");
    expect(feeds.at(-1)?.status?.conflictCount).toBe(2);

    // Reconnect sends a fresh subscribe_memory frame.
    transport.setState("open");
    const secondSub = transport.sent.at(-1);
    expect(secondSub?.type).toBe("subscribe_memory");
    if (secondSub?.type !== "subscribe_memory") throw new Error("Expected second subscribe_memory");
    expect(secondSub.subId).not.toBe(firstSub.subId);

    transport.emitFrame({
      type: "memory_status",
      subId: secondSub.subId,
      status: sampleStatus({ conflictCount: 0 }),
    });
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.conflictCount).toBe(0);

    unsub();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: secondSub.subId });
  });

  it("wires subscribe_memory through HostClient.watchMemoryStatus with exact contract frames", () => {
    const transport = new StubTransport("open");
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    const feeds: MemoryStatusFeed[] = [];
    const unsub = client.watchMemoryStatus((feed) => feeds.push(feed));

    const subFrame = transport.sent.find((f) => f.type === "subscribe_memory");
    expect(subFrame?.type).toBe("subscribe_memory");
    if (subFrame?.type !== "subscribe_memory") throw new Error("Expected subscribe_memory");

    transport.emitFrame({
      type: "memory_status",
      subId: subFrame.subId,
      status: sampleStatus({ fileCount: 7 }),
    });
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.fileCount).toBe(7);

    unsub();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: subFrame.subId });
    client.close();
  });

  it("handles scoped not_available error, unscoped bad_frame, and bounded reply timeout cleanly", async () => {
    const scopedTransport = new StubTransport("open");
    const scopedFeeds: MemoryStatusFeed[] = [];
    const unsubScoped = watchMemoryStatus(scopedTransport, (feed) => scopedFeeds.push(feed));
    const sub1 = scopedTransport.sent[0];
    if (sub1?.type !== "subscribe_memory") throw new Error("Expected subscribe_memory");
    scopedTransport.emitFrame({
      type: "error",
      subId: sub1.subId,
      code: "not_available",
      message: "memory is not available on this host",
    });
    expect(scopedFeeds.at(-1)).toEqual({
      state: "unavailable",
      status: null,
      message: "memory is not available on this host",
    });
    unsubScoped();

    const oldTransport = new StubTransport("open");
    const oldFeeds: MemoryStatusFeed[] = [];
    const unsubOld = watchMemoryStatus(oldTransport, (feed) => oldFeeds.push(feed));
    oldTransport.emitFrame({
      type: "error",
      code: "bad_frame",
      message: "not a valid subscribe_memory frame",
    });
    expect(oldFeeds.at(-1)?.state).toBe("unavailable");
    unsubOld();

    const silentTransport = new StubTransport("open");
    const timeoutFeeds: MemoryStatusFeed[] = [];
    const unsubTimeout = watchMemoryStatus(silentTransport, (feed) => timeoutFeeds.push(feed), {
      timeoutMs: 20,
    });
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(timeoutFeeds.at(-1)?.state).toBe("unavailable");
    unsubTimeout();
  });
});

describe("memory command wrappers (1:1 @goat2/contracts-rs payloads)", () => {
  it("sends exact memory_list_files and memory_read_file (includeHistory) frames and unwraps CommandValue", async () => {
    const sampleEntry: MemoryFileEntry = {
      path: "projects/goat2.md",
      kind: "project",
      bytes: 248,
      revision: "rev-001",
      updatedAt: "2026-12-01T12:00:00Z",
      synced: true,
      virtualMerged: false,
      hasConflict: false,
      provenance: "thread:thr-1",
    };
    const sampleDoc: MemoryFileDocument = {
      path: "projects/goat2.md",
      kind: "project",
      content: "# GOAT 2\n",
      revision: "rev-002",
      bytes: 9,
      updatedAt: "2026-12-01T12:05:00Z",
      synced: true,
      virtualMerged: false,
      history: [
        {
          revision: "rev-001",
          at: "2026-12-01T11:55:00Z",
          actor: "user",
          source: "thread:thr-1#msg-1",
          content: "# GOAT 2\n",
        },
      ],
      conflicts: [],
    };

    const { client, sent } = makeStubClient((body) => {
      if (body.type === "memory_list_files") return okResult({ memoryFiles: [sampleEntry] });
      if (body.type === "memory_read_file") return okResult({ memoryFile: sampleDoc });
      return errResult("unavailable", "not_available", "unsupported");
    });

    const list = await memoryListFiles(client, { prefix: "projects/", includeConflicts: true });
    expect(list).toEqual({ ok: true, value: [sampleEntry] });
    expect(sent[0]).toEqual({
      type: "memory_list_files",
      prefix: "projects/",
      includeConflicts: true,
    });

    const doc = await memoryReadFile(client, { path: "projects/goat2.md", includeHistory: true });
    expect(doc).toEqual({ ok: true, value: sampleDoc });
    expect(sent[1]).toEqual({
      type: "memory_read_file",
      path: "projects/goat2.md",
      includeHistory: true,
    });
  });

  it("handles memory_write_file success, memory_conflict, memory_shrink_refused, memory_secret_refused, memory_cap_exceeded, and memory_store_full", async () => {
    let mode: "ok" | "conflict" | "shrink" | "secret" | "cap" | "full" = "ok";
    const { client, sent } = makeStubClient(() => {
      if (mode === "ok") {
        return okResult({
          memoryEdit: {
            path: "projects/goat2.md",
            revision: "rev-003",
            previousRevision: "rev-002",
            bytes: 42,
            created: false,
          },
        });
      }
      if (mode === "conflict") {
        return errResult("conflict", "memory_conflict", "Memory file revision mismatch", {
          currentRevision: "rev-009",
          currentContent: "# Latest on peer\n",
        });
      }
      if (mode === "shrink") {
        return errResult("failed_precondition", "memory_shrink_refused", "Shrink gate refused", {
          path: "projects/goat2.md",
          oldBytes: 5000,
          newBytes: 200,
          dropPercent: 96,
        });
      }
      if (mode === "secret") {
        return errResult("invalid_request", "memory_secret_refused", "Secret detected", {
          rules: ["openai_key"],
        });
      }
      if (mode === "cap") {
        return errResult("failed_precondition", "memory_cap_exceeded", "File exceeds cap", {
          path: "USER.md",
          bytes: 9000,
          maxBytes: 8192,
        });
      }
      return errResult("failed_precondition", "memory_store_full", "Store full", {
        currentBytes: MEMORY_FILES_HARD_BYTES,
        projectedBytes: MEMORY_FILES_HARD_BYTES + 1024,
        hardBytes: MEMORY_FILES_HARD_BYTES,
      });
    });

    const ok = await memoryWriteFile(client, {
      path: "projects/goat2.md",
      content: "# Updated\n",
      baseRevision: "rev-002",
      allowShrink: false,
    });
    expect(ok).toEqual({
      ok: true,
      value: {
        status: "ok",
        edit: {
          path: "projects/goat2.md",
          revision: "rev-003",
          previousRevision: "rev-002",
          bytes: 42,
          created: false,
        },
      },
    });
    expect(sent[0]).toEqual({
      type: "memory_write_file",
      path: "projects/goat2.md",
      content: "# Updated\n",
      baseRevision: "rev-002",
      allowShrink: false,
    });

    mode = "conflict";
    expect(
      await memoryWriteFile(client, {
        path: "projects/goat2.md",
        content: "# Local\n",
        baseRevision: "rev-002",
      }),
    ).toEqual({
      ok: true,
      value: {
        status: "conflict",
        currentRevision: "rev-009",
        currentContent: "# Latest on peer\n",
      },
    });

    mode = "shrink";
    expect(
      await memoryWriteFile(client, {
        path: "projects/goat2.md",
        content: "# Short\n",
        baseRevision: "rev-002",
      }),
    ).toEqual({
      ok: true,
      value: {
        status: "shrink_refused",
        path: "projects/goat2.md",
        oldBytes: 5000,
        newBytes: 200,
        dropPercent: 96,
      },
    });

    mode = "secret";
    expect(await memoryWriteFile(client, { path: "USER.md", content: "secret" })).toEqual({
      ok: false,
      kind: "secret_refused",
      message: "Save blocked because this page appears to contain a secret or credential.",
    });

    mode = "cap";
    expect(await memoryWriteFile(client, { path: "USER.md", content: "x" })).toEqual({
      ok: false,
      kind: "too_large",
      message: "This memory page exceeds the size limit.",
    });

    mode = "full";
    expect(await memoryWriteFile(client, { path: "USER.md", content: "x" })).toEqual({
      ok: false,
      kind: "budget_full",
      message:
        "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    });
  });

  it("maps host jargon error reasons (memory_forgotten, memory_path_invalid) to plain-language copy", async () => {
    const { client } = makeStubClient((body) => {
      if (body.type === "memory_write_file" && body.path === "forgotten.md") {
        return errResult(
          "failed_precondition",
          "memory_forgotten",
          "Memory content is suppressed by forget tombstone fg-123.",
        );
      }
      return errResult(
        "invalid_request",
        "memory_path_invalid",
        "Memory path .history/x.jsonl is read-only.",
      );
    });

    expect(await memoryWriteFile(client, { path: "forgotten.md", content: "x" })).toEqual({
      ok: false,
      kind: "forgotten",
      message: "This content was previously forgotten and cannot be saved again.",
    });

    expect(await memoryWriteFile(client, { path: ".history/x.jsonl", content: "x" })).toEqual({
      ok: false,
      kind: "failed",
      message: "This memory page cannot be written to.",
    });
  });

  it("sends exact memory_search, memory_forget, memory_sync_now, memory_compact, memory_rebuild_index, and update_settings frames", async () => {
    const status = sampleStatus();
    const { client, sent } = makeStubClient((body) => {
      switch (body.type) {
        case "memory_search":
          return okResult({
            memorySearch: {
              query: "Rust host",
              hits: [
                {
                  path: "projects/goat2.md",
                  kind: "project",
                  line: 3,
                  endLine: 3,
                  excerpt: "- Uses Rust host and React web UI.",
                  matchKind: "fts",
                  score: 420,
                  revision: "rev-002",
                  updatedAt: "2026-12-01T12:05:00Z",
                },
              ],
              incomplete: false,
              incompleteReasons: [],
              scannedFiles: 4,
            },
          });
        case "memory_forget":
          return okResult({
            memoryForget: {
              tombstoneId: "tomb-001",
              removedFiles: [],
              updatedFiles: ["USER.md"],
              scrubbedHistoryEntries: 2,
              purgedOps: 1,
              removedConflicts: 0,
              noop: false,
            },
          });
        case "memory_sync_now":
          return okResult({ memoryStatus: status });
        case "memory_compact":
          return okResult({
            memoryCompact: {
              journalDeletedOps: 120,
              inboxPrunedOps: 4,
              historyTrimmedEntries: 9,
              reclaimedBytes: 262_144,
              budget: status.budget,
            },
          });
        case "memory_rebuild_index":
          return okResult({
            memoryRebuildIndex: {
              indexedFiles: 12,
              durationMs: 37,
              indexState: "ready",
            },
          });
        case "update_settings":
          return okResult({});
        default:
          return errResult("unavailable", "not_available", "unsupported");
      }
    });

    const search = await memorySearch(client, {
      query: "Rust host",
      scope: "project",
      projectKey: "goat2",
      limit: 20,
    });
    expect(search.ok).toBe(true);
    if (search.ok) {
      expect(search.value.hits[0]?.excerpt).toBe("- Uses Rust host and React web UI.");
      expect(search.value.scannedFiles).toBe(4);
    }
    expect(sent[0]).toEqual({
      type: "memory_search",
      query: "Rust host",
      scope: "project",
      projectKey: "goat2",
      limit: 20,
    });

    const forget = await memoryForget(client, {
      path: "USER.md",
      sentence: "Secret preference",
      sourceId: "src-001",
    });
    expect(forget.ok).toBe(true);
    if (forget.ok) expect(forget.value.tombstoneId).toBe("tomb-001");
    expect(sent[1]).toEqual({
      type: "memory_forget",
      path: "USER.md",
      sentence: "Secret preference",
      sourceId: "src-001",
    });

    const sync = await memorySyncNow(client, { deviceId: "dev-mbp" });
    expect(sync).toEqual({ ok: true, value: status });
    expect(sent[2]).toEqual({ type: "memory_sync_now", deviceId: "dev-mbp" });

    const compact = await memoryCompact(client);
    expect(compact.ok).toBe(true);
    if (compact.ok) expect(compact.value.reclaimedBytes).toBe(262_144);
    expect(sent[3]).toEqual({ type: "memory_compact" });

    const rebuild = await memoryRebuildIndex(client);
    expect(rebuild).toEqual({
      ok: true,
      value: { indexedFiles: 12, durationMs: 37, indexState: "ready" },
    });
    expect(sent[4]).toEqual({ type: "memory_rebuild_index" });

    const settings = await updateMemorySettings(client, {
      memoryEnabled: false,
      memorySyncEnabled: true,
    });
    expect(settings).toEqual({ ok: true, value: undefined });
    expect(sent[5]).toEqual({
      type: "update_settings",
      memoryEnabled: false,
      memorySyncEnabled: true,
    });
  });
});
