import { describe, expect, it } from "vitest";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, CommandBody, CommandResult, HostFrame, ThreadId } from "./wire.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { memoryDreamPending, memoryDreamResolve, memoryTurnReceipt } from "./memoryReview.ts";
import {
  MEMORY_BOT_L1_MAX_CHARS,
  MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_FOLDERS,
  MEMORY_HISTORY_GLOBAL_MAX_BYTES,
  MEMORY_RULES_L1_MAX_CHARS,
  MEMORY_SYNC_JOURNAL_HARD_BYTES,
  MEMORY_SYNC_JOURNAL_TARGET_BYTES,
  MEMORY_USER_L1_MAX_CHARS,
  memoryCancelDream,
  memoryCompact,
  memoryDreamNow,
  memoryEffectivePrompt,
  memoryForget,
  memoryListFiles,
  memoryListHistoryRuns,
  memoryReadFile,
  memoryRebuildIndex,
  memoryRemoveFile,
  memoryRevertRun,
  memorySearch,
  memorySemanticAction,
  memorySyncNow,
  memoryWriteFile,
  readMemoryStatusDetail,
  updateBotMemoryIsolation,
  updateMemorySettings,
  watchMemoryStatus,
  type MemoryClientLike,
  type MemoryCommandOutcome,
  type MemoryEditResult,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemoryStatusFeed,
  type MemoryStatusSnapshot,
  type TurnMemoryReceipt,
} from "./memory.ts";

class StubTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  private readonly stateCbs = new Set<(state: ConnectionState) => void>();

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

  pushStatus(subId: string, overrides?: Partial<MemoryStatusSnapshot>) {
    this.emitFrame({ type: "memory_status", subId, status: sampleStatus(overrides) });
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

type ReplyValue = NonNullable<CommandResult["value"]>;

// Older hosts send snake_case fields outside the generated camelCase CommandValue.
function legacyReply(field: `memory_${string}`, value: object): ReplyValue {
  return { [field]: value };
}

function withReplies(replies: Partial<Record<CommandBody["type"], ReplyValue>>) {
  return makeStubClient(({ type }) => {
    const value = replies[type];
    return value === undefined ? errResult("unavailable", "not_available", "unsupported") : okResult(value);
  });
}

function expectSuccess<T>(result: MemoryCommandOutcome<T>): T {
  expect(result.ok).toBe(true);
  if (!result.ok) throw new Error(result.message);
  return result.value;
}

function okResult(value: ReplyValue): CommandResult {
  return { type: "command_result", reqId: "req-1", ok: true, value };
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

function watchStatus(options?: { timeoutMs: number }) {
  const transport = new StubTransport();
  const feeds: MemoryStatusFeed[] = [];
  const unsub = watchMemoryStatus(transport, (feed) => feeds.push(feed), options);
  return { transport, feeds, unsub };
}

describe("watchMemoryStatus and HostClient.watchMemoryStatus", () => {
  it("subscribes with exact subscribe_memory frame, receives memory_status updates, handles reconnect, and unsubscribes", () => {
    const { transport, feeds, unsub } = watchStatus();
    expect(feeds[0]?.state).toBe("loading");
    const firstSub = transport.sent[0];
    expect(firstSub?.type).toBe("subscribe_memory");
    if (firstSub?.type !== "subscribe_memory") throw new Error("Expected subscribe_memory");

    transport.pushStatus(firstSub.subId);
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.deviceId).toBe("dev-mac-studio");
    expect(feeds.at(-1)?.status?.sync.peers[0]?.state).toBe("caught_up");

    // Live delta push updates snapshot cleanly.
    transport.pushStatus(firstSub.subId, { conflictCount: 2, indexState: "building" });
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

    transport.pushStatus(secondSub.subId, { conflictCount: 0 });
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.conflictCount).toBe(0);

    unsub();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: secondSub.subId });
  });

  it("wires subscribe_memory through HostClient.watchMemoryStatus with exact contract frames", () => {
    const transport = new StubTransport();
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

    transport.pushStatus(subFrame.subId, { fileCount: 7 });
    expect(feeds.at(-1)?.state).toBe("ready");
    expect(feeds.at(-1)?.status?.fileCount).toBe(7);

    unsub();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: subFrame.subId });
    client.close();
  });

  it("handles scoped not_available error, unscoped bad_frame, and bounded reply timeout cleanly", async () => {
    const scoped = watchStatus();
    const sub1 = scoped.transport.sent[0];
    if (sub1?.type !== "subscribe_memory") throw new Error("Expected subscribe_memory");
    scoped.transport.emitFrame({
      type: "error",
      subId: sub1.subId,
      code: "not_available",
      message: "memory is not available on this host",
    });
    expect(scoped.feeds.at(-1)).toEqual({
      state: "unavailable",
      status: null,
      message: "memory is not available on this host",
      retry: expect.any(Function),
    });
    scoped.unsub();

    const old = watchStatus();
    old.transport.emitFrame({
      type: "error",
      code: "bad_frame",
      message: "not a valid subscribe_memory frame",
    });
    expect(old.feeds.at(-1)?.state).toBe("unavailable");
    old.unsub();

    const silent = watchStatus({ timeoutMs: 20 });
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(silent.feeds.at(-1)?.state).toBe("unavailable");
    silent.unsub();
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

    const { client, sent } = withReplies({
      memory_list_files: { memoryFiles: [sampleEntry] },
      memory_read_file: { memoryFile: sampleDoc },
    });

    const listOptions = { prefix: "projects/", includeConflicts: true };
    const list = await memoryListFiles(client, { ...listOptions });
    expect(list).toEqual({ ok: true, value: [sampleEntry] });
    expect(sent[0]).toEqual({ type: "memory_list_files", ...listOptions });

    const docOptions = { path: "projects/goat2.md", includeHistory: true };
    const doc = await memoryReadFile(client, { ...docOptions });
    expect(doc).toEqual({ ok: true, value: sampleDoc });
    expect(sent[1]).toEqual({ type: "memory_read_file", ...docOptions });
  });

  it("handles memory_write_file success, memory_conflict, memory_shrink_refused, memory_secret_refused, memory_cap_exceeded, and memory_store_full", async () => {
    const project = { path: "projects/goat2.md", baseRevision: "rev-002" };
    const update = { ...project, content: "# Updated\n", allowShrink: false };
    const edit: MemoryEditResult = {
      path: "projects/goat2.md",
      revision: "rev-003",
      previousRevision: "rev-002",
      bytes: 42,
      created: false,
    };
    let reply = okResult({ memoryEdit: { ...edit } });
    const { client, sent } = makeStubClient(() => reply);
    const ok = await memoryWriteFile(client, { ...update });
    expect(ok).toEqual({ ok: true, value: { status: "ok", edit } });
    expect(sent[0]).toEqual({ type: "memory_write_file", ...update });

    const conflict = { currentRevision: "rev-009", currentContent: "# Latest on peer\n" };
    reply = errResult("conflict", "memory_conflict", "Memory file revision mismatch", { ...conflict });
    expect(await memoryWriteFile(client, { ...project, content: "# Local\n" })).toEqual({
      ok: true,
      value: { status: "conflict", ...conflict },
    });

    const shrink = { path: "projects/goat2.md", oldBytes: 5000, newBytes: 200, dropPercent: 96 };
    reply = errResult("failed_precondition", "memory_shrink_refused", "Shrink gate refused", { ...shrink });
    expect(await memoryWriteFile(client, { ...project, content: "# Short\n" })).toEqual({
      ok: true,
      value: { status: "shrink_refused", ...shrink },
    });

    reply = errResult("invalid_request", "memory_secret_refused", "Secret detected", { rules: ["openai_key"] });
    expect(await memoryWriteFile(client, { path: "USER.md", content: "secret" })).toEqual({
      ok: false,
      kind: "secret_refused",
      message: "Save blocked because this page appears to contain a secret or credential.",
    });

    reply = errResult("failed_precondition", "memory_cap_exceeded", "File exceeds cap", {
      path: "USER.md",
      bytes: 9000,
      maxBytes: 8192,
    });
    expect(await memoryWriteFile(client, { path: "USER.md", content: "x" })).toEqual({
      ok: false,
      kind: "too_large",
      message: "This memory page exceeds the size limit.",
    });

    reply = errResult("failed_precondition", "memory_store_full", "Store full", {
      currentBytes: MEMORY_FILES_HARD_BYTES,
      projectedBytes: MEMORY_FILES_HARD_BYTES + 1024,
      hardBytes: MEMORY_FILES_HARD_BYTES,
    });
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
    const { client, sent } = withReplies({
      memory_search: {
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
      },
      memory_forget: {
        memoryForget: {
          tombstoneId: "tomb-001",
          removedFiles: [],
          updatedFiles: ["USER.md"],
          scrubbedHistoryEntries: 2,
          purgedOps: 1,
          removedConflicts: 0,
          noop: false,
        },
      },
      memory_sync_now: { memoryStatus: status },
      memory_compact: {
        memoryCompact: {
          journalDeletedOps: 120,
          inboxPrunedOps: 4,
          historyTrimmedEntries: 9,
          reclaimedBytes: 262_144,
          budget: status.budget,
        },
      },
      memory_rebuild_index: {
        memoryRebuildIndex: {
          indexedFiles: 12,
          durationMs: 37,
          indexState: "ready",
        },
      },
      update_settings: {},
    });

    const searchOptions = { query: "Rust host", scope: "project", projectKey: "goat2", limit: 20 } as const;
    const search = expectSuccess(await memorySearch(client, { ...searchOptions }));
    expect(search.hits[0]?.excerpt).toBe("- Uses Rust host and React web UI.");
    expect(search.scannedFiles).toBe(4);
    expect(sent[0]).toEqual({ type: "memory_search", ...searchOptions });

    const forgetOptions = { path: "USER.md", sentence: "Secret preference", sourceId: "src-001" };
    const forget = expectSuccess(await memoryForget(client, { ...forgetOptions }));
    expect(forget.tombstoneId).toBe("tomb-001");
    expect(sent[1]).toEqual({ type: "memory_forget", ...forgetOptions });

    const sync = await memorySyncNow(client, { deviceId: "dev-mbp" });
    expect(sync).toEqual({ ok: true, value: status });
    expect(sent[2]).toEqual({ type: "memory_sync_now", deviceId: "dev-mbp" });

    const compact = expectSuccess(await memoryCompact(client));
    expect(compact.reclaimedBytes).toBe(262_144);
    expect(sent[3]).toEqual({ type: "memory_compact" });

    const rebuild = await memoryRebuildIndex(client);
    expect(rebuild).toEqual({
      ok: true,
      value: { indexedFiles: 12, durationMs: 37, indexState: "ready" },
    });
    expect(sent[4]).toEqual({ type: "memory_rebuild_index" });

    const settingsOptions = { memoryEnabled: false, memorySyncEnabled: true };
    const settings = await updateMemorySettings(client, { ...settingsOptions });
    expect(settings).toEqual({ ok: true, value: undefined });
    expect(sent[5]).toEqual({ type: "update_settings", ...settingsOptions });
  });
  it("reads and resolves staged dream reviews and turn receipts with exact frames and valid empty results", async () => {
    const proposal = {
      runId: "dream-1",
      at: "2026-12-02T00:00:00Z",
      baseSha256: "abc123",
      proposedContent: "# Rules\nBe clear.",
      unifiedDiff: "+Be clear.",
    };
    const receipt = {
      threadId: "thread-1",
      turnId: "run-1",
      entries: [{
        id: "memory-1",
        kind: "recalled",
        path: "USER.md",
        query: "tea",
        excerpt: "Likes tea",
        recordedAt: "2026-12-02T00:00:00Z",
      }],
      recalledIds: ["memory-1"],
      writtenIds: [],
      truncated: false,
      incomplete: false,
      updatedAt: "2026-12-02T00:00:00Z",
    } satisfies TurnMemoryReceipt;
    const { client, sent } = withReplies({
      memory_dream_pending: { memoryDreamPending: proposal },
      memory_dream_resolve: { memoryDreamResolved: true },
      memory_turn_receipt: { memoryTurnReceipt: receipt },
    });
    expect(await memoryDreamPending(client)).toEqual({ ok: true, value: proposal });
    expect(await memoryDreamResolve(client, { approve: true, expectedRunId: "dream-1" })).toEqual({ ok: true, value: true });
    const turn = await memoryTurnReceipt(client, { threadId: "thread-1" as ThreadId, turnId: "run-1" });
    expect(turn).toEqual({ ok: true, value: receipt });
    expect(sent).toEqual([
      { type: "memory_dream_pending" },
      { type: "memory_dream_resolve", approve: true, expectedRunId: "dream-1" },
      { type: "memory_turn_receipt", threadId: "thread-1", turnId: "run-1" },
    ]);

    const empty = makeStubClient(() => okResult({}));
    expect(await memoryDreamPending(empty.client)).toEqual({ ok: true, value: null });
    expect(await memoryTurnReceipt(empty.client, { threadId: "thread-1" as ThreadId, turnId: "run-1" })).toEqual({ ok: true, value: null });
    const malformed = makeStubClient(() => okResult({ memoryDreamPending: { runId: 1 } as never }));
    expect((await memoryDreamPending(malformed.client)).ok).toBe(false);
  });
});

describe("Memory v2 constants, readMemoryStatusDetail, and v2 command wrappers", () => {
  it.each([undefined, false, true])("preserves omitted and explicit wire booleans: %s", (value) => {
    const detail = readMemoryStatusDetail({
      ...sampleStatus(),
      semantic: { enabled: value },
      dreamEnabled: value,
      dreamRequireL1Approval: value,
    } as unknown as MemoryStatusSnapshot);
    expect(detail.semantic.enabled).toBe(value === true);
    expect(detail.dreamEnabled).toBe(value === true);
    expect(detail.dreamRequireL1Approval).toBe(value === true);
  });
  it("exports §8.1 constants, extended folders, and fills graceful defaults for older hosts", () => {
    expect(MEMORY_USER_L1_MAX_CHARS).toBe(2_000);
    expect(MEMORY_RULES_L1_MAX_CHARS).toBe(2_500);
    expect(MEMORY_BOT_L1_MAX_CHARS).toBe(2_000);
    expect(MEMORY_HISTORY_GLOBAL_MAX_BYTES).toBe(16 * 1024 * 1024);
    expect(MEMORY_FOLDERS).toContain("machines/");
    expect(MEMORY_FOLDERS).toContain("companies/");
    expect(MEMORY_FOLDERS).toContain("bots/");

    // Older host omitting all v2 fields gets graceful defaults
    const legacyDetail = readMemoryStatusDetail(sampleStatus());
    expect(legacyDetail).toEqual({
      hasV2Fields: false,
      memoryRootPath: null,
      semantic: {
        enabled: false,
        state: "not_downloaded",
        modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
        indexedChunks: 0,
        staleFiles: 0,
        ramBytes: 0,
      },
      episodicRetention: "90d",
      dreamEnabled: false,
      dreamRequireL1Approval: false,
      dreamLeaderDevice: null,
      dreamPendingSessions: 0,
      dreamLastRunAt: null,
      dreamStage: null,
      hasGitDir: false,
      dreamModel: { mode: "auto" },
      dreamResolvedModel: null,
      dreamResolvedMode: null,
      dreamFallbackReason: null,
      dreamLastRunTier: null,
      dreamLastRunModel: null,
      dreamLastRunSummary: null,
      dreamRecentOutcomes: [],
    });

    // Supports camelCase v2 status fields
    const v2Camel: MemoryStatusSnapshot = {
      ...sampleStatus(),
      memoryRootPath: "/Users/demo/.goat/memory",
      episodicRetention: "30d",
      dreamEnabled: false,
      dreamRequireL1Approval: false,
      dreamLeaderDevice: "Home Mac",
      dreamPendingSessions: 9,
      dreamLastRunAt: "2026-12-02T04:00:00Z",
      dreamStage: "consolidate",
      hasGitDir: true,
      dreamRecentOutcomes: [
        { runId: "dream-b", status: "failed", finishedAt: "2026-12-02T04:02:00Z", factsWritten: 0, error: "I/O error: disk full" },
        { runId: "dream-a", status: "completed", finishedAt: "2026-12-02T04:01:00Z", factsWritten: 3, fallbackReason: "agentic_timeout" },
      ],
      semantic: {
        enabled: true,
        state: "ready_warm",
        modelId: "hotchpotch/bekko-embedding-v1-a8m",
        downloadPercent: 100,
        indexedChunks: 48,
        staleFiles: 2,
        lastBuiltAt: "2026-12-02T04:00:00Z",
        vectorBuild: { reason: "changed_files", provider: "bekko", outcome: "committed", items: 2, chunks: 48, durationMs: 12 },
        ramBytes: 93_000_000,
      },
    };
    const camelDetail = readMemoryStatusDetail(v2Camel);
    expect(camelDetail.memoryRootPath).toBe("/Users/demo/.goat/memory");
    expect(camelDetail.episodicRetention).toBe("30d");
    expect(camelDetail.dreamEnabled).toBe(false);
    expect(camelDetail.dreamPendingSessions).toBe(9);
    expect(camelDetail.dreamStage).toBe("consolidate");
    expect(camelDetail.hasGitDir).toBe(true);
    expect(camelDetail.semantic.state).toBe("ready_warm");
    expect(camelDetail.semantic.indexedChunks).toBe(48);
    expect(camelDetail.semantic.lastBuiltAt).toBe("2026-12-02T04:00:00Z");
    expect(camelDetail.semantic.vectorBuild).toEqual({ reason: "changed_files", provider: "bekko", outcome: "committed", items: 2, chunks: 48, durationMs: 12 });
    expect(camelDetail.dreamRecentOutcomes).toEqual([
      { runId: "dream-b", status: "failed", finishedAt: "2026-12-02T04:02:00Z", factsWritten: 0, error: "I/O error: disk full" },
      { runId: "dream-a", status: "completed", finishedAt: "2026-12-02T04:01:00Z", factsWritten: 3, fallbackReason: "agentic_timeout" },
    ]);

    // Supports snake_case wire payloads defensively
    const snakeRaw = {
      ...sampleStatus(),
      memory_root_path: "/srv/memory",
      episodic_retention: "never",
      dream_enabled: true,
      dream_require_l1_approval: false,
      dream_leader_device: "studio-1",
      dream_pending_sessions: 4,
      dream_last_run_at: "2026-12-01T23:00:00Z",
      dream_stage: "gate",
      has_git_dir: true,
      dream_recent_outcomes: [
        { run_id: "dream-c", status: "skipped", finished_at: "2026-12-01T23:01:00Z", facts_written: 0, note: "cancelled" },
        { run_id: "", status: "completed" },
        { run_id: "dream-d", status: "exploded" },
        "not an outcome",
      ],
      semantic: {
        enabled: true,
        state: "downloading",
        model_id: "hotchpotch/bekko-embedding-v1-a8m",
        download_percent: 64,
        indexed_chunks: 12,
        stale_files: 1,
        last_built_at: "2026-12-01T23:00:00Z",
        ram_bytes: 0,
      },
    } as unknown as MemoryStatusSnapshot;
    const snakeDetail = readMemoryStatusDetail(snakeRaw);
    expect(snakeDetail.memoryRootPath).toBe("/srv/memory");
    expect(snakeDetail.episodicRetention).toBe("never");
    expect(snakeDetail.dreamRequireL1Approval).toBe(false);
    expect(snakeDetail.dreamLeaderDevice).toBe("studio-1");
    expect(snakeDetail.dreamStage).toBe("gate");
    expect(snakeDetail.hasGitDir).toBe(true);
    expect(snakeDetail.semantic.state).toBe("downloading");
    expect(snakeDetail.semantic.downloadPercent).toBe(64);
    expect(snakeDetail.semantic.lastBuiltAt).toBe("2026-12-01T23:00:00Z");
    // Malformed outcomes are dropped, never surfaced as a settled run.
    expect(snakeDetail.dreamRecentOutcomes).toEqual([
      { runId: "dream-c", status: "skipped", finishedAt: "2026-12-01T23:01:00Z", factsWritten: 0, note: "cancelled" },
    ]);
  });

  it("sends v2 commands and parses camelCase/snake_case responses cleanly", async () => {
    const { client, sent } = withReplies({
      memory_dream_now: legacyReply("memory_dream", {
        run_id: "run-dream-1",
        status: "completed",
        started_at: "2026-12-02T04:00:00Z",
        finished_at: "2026-12-02T04:00:01Z",
        facts_written: 3,
        conflicts: [],
        watermarks: [],
        bounded: false,
      }),
      memory_cancel_dream: {},
      memory_list_history_runs: legacyReply("memory_history_runs", [
        {
          run_id: "run-1",
          kind: "dreaming",
          at: "2026-12-02T04:00:00Z",
          actor: "dream",
          device_id: "mac-studio",
          summary: "Consolidated",
          revertible: true,
          reverted_by: null,
          files: [
            {
              page_id: "p1",
              path: "machines/mac-studio.md",
              before_revision: "rev-1",
              after_revision: "rev-2",
              unified_diff: "@@ -1 +1 @@\n-old\n+new",
              facts_added: 2,
              facts_moved_to_history: 1,
              facts_removed: 0,
            },
          ],
        },
      ]),
      memory_revert_run: legacyReply("memory_revert", {
        revert_run_id: "run-rev-1",
        target_run_id: "run-1",
        restored_files: ["machines/mac-studio.md"],
        skipped_tombstoned: 1,
        merged_with_later_edits: ["USER.md"],
      }),
      memory_semantic_action: legacyReply("memory_semantic", {
        enabled: true,
        state: "ready_warm",
        model_id: MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
        download_percent: 100,
        indexed_chunks: 30,
        stale_files: 0,
        ram_bytes: 93_323_264,
      }),
      memory_effective_prompt: legacyReply("memory_effective_prompt", {
        bot_id: "ops-bot",
        exclude_shared_memory: true,
        l1_hash: "abc12345",
        slots: [
          {
            slot: "bot",
            path: "bots/ops-bot/MEMORY.md",
            chars_used: 420,
            chars_budget: 2000,
            truncated_chars: 0,
            included: true,
          },
        ],
        rendered: "<goat_memory l1_hash=\"abc12345\"></goat_memory>",
      }),
      memory_remove_file: legacyReply("memory_remove", { path: "projects/old.md", run_id: "run-rm-1", removed: true }),
      update_settings: {},
      update_bot: {},
    });

    const dream = expectSuccess(await memoryDreamNow(client, { dryRun: true }));
    expect(dream.runId).toBe("run-dream-1");
    expect(dream.status).toBe("completed");
    expect(dream.factsWritten).toBe(3);

    expect(await memoryCancelDream(client)).toEqual({ ok: true, value: undefined });

    const runs = expectSuccess(await memoryListHistoryRuns(client, { limit: 10, kind: "dreaming" }));
    expect(runs).toHaveLength(1);
    expect(runs[0]?.files[0]?.factsAdded).toBe(2);

    const revert = expectSuccess(await memoryRevertRun(client, { runId: "run-1", path: "machines/mac-studio.md" }));
    expect(revert.revertRunId).toBe("run-rev-1");
    expect(revert.skippedTombstoned).toBe(1);
    expect(revert.mergedWithLaterEdits).toEqual(["USER.md"]);

    const sem = expectSuccess(await memorySemanticAction(client, { action: "prewarm" }));
    expect(sem.state).toBe("ready_warm");

    const prompt = expectSuccess(await memoryEffectivePrompt(client, { botId: "ops-bot" }));
    expect(prompt.botId).toBe("ops-bot");
    expect(prompt.excludeSharedMemory).toBe(true);
    expect(prompt.slots[0]?.charsUsed).toBe(420);

    const removed = await memoryRemoveFile(client, { path: "projects/old.md", baseRevision: "rev-1" });
    expect(removed).toEqual({ ok: true, value: { path: "projects/old.md", runId: "run-rm-1", removed: true } });

    const v2Settings = await updateMemorySettings(client, {
      memoryEpisodicRetention: "30d",
      memoryDreamEnabled: false,
      memoryDreamRequireL1Approval: true,
      memorySemanticEnabled: false,
    });
    expect(v2Settings).toEqual({ ok: true, value: undefined });

    const botIso = await updateBotMemoryIsolation(client, { botId: "ops-bot", excludeSharedMemory: true });
    expect(botIso).toEqual({ ok: true, value: undefined });

    expect(sent.map((frame) => frame.type)).toEqual([
      "memory_dream_now",
      "memory_cancel_dream",
      "memory_list_history_runs",
      "memory_revert_run",
      "memory_semantic_action",
      "memory_effective_prompt",
      "memory_remove_file",
      "update_settings",
      "update_bot",
    ]);
    expect(sent[8]).toEqual({ type: "update_bot", botId: "ops-bot", excludeSharedMemory: true });
  });
});
