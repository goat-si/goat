import { describe, expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import {
  FakeMemory,
  type MemoryCommandFrame,
  type MemorySceneKind,
  type MemoryV2CommandFrame,
} from "./fakeMemory.ts";
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_SHRINK_GATE_MIN_BYTES,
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
  updateMemorySettings,
  type MemoryClientLike,
  type MemoryCommandOutcome,
  type MemorySyncPeerState,
} from "./memory.ts";
import type { CommandBody, CommandResult, HostFrame, HostSettings } from "./wire.ts";

const supportedCommands = new Set<string>([
  "memory_list_files", "memory_read_file", "memory_write_file", "memory_search",
  "memory_forget", "memory_sync_now", "memory_compact", "memory_rebuild_index",
  "memory_dream_now", "memory_cancel_dream", "memory_list_history_runs", "memory_revert_run",
  "memory_semantic_action", "memory_effective_prompt", "memory_remove_file",
] satisfies Array<MemoryCommandFrame["type"] | MemoryV2CommandFrame["type"]>);

function expectSuccess<T>(result: MemoryCommandOutcome<T>): T {
  expect(result.ok).toBe(true);
  if (!result.ok) throw new Error(result.message);
  return result.value;
}

function createHarness(kind: MemorySceneKind) {
  const frames: HostFrame[] = [];
  let tick = 0;
  let reqSeq = 0;
  const fake = new FakeMemory(kind, {
    emit: (frame) => { frames.push(frame); },
    now: () => `2026-12-01T15:00:${String(++tick).padStart(2, "0")}Z`,
  });

  const client: MemoryClientLike = {
    async command<T extends CommandBody>(body: T): Promise<CommandResult> {
      const reqId = `req-${++reqSeq}`;
      const clientRequestId = `creq-${reqSeq}`;
      if (!supportedCommands.has(body.type)) {
        return {
          type: "command_result",
          reqId,
          ok: false,
          error: {
            code: "unavailable",
            reason: "not_available",
            message: "Unsupported command",
            retryable: false,
          },
        };
      }
      const reply = fake.handleCommand({
        ...body,
        reqId,
        clientRequestId,
      } as unknown as MemoryCommandFrame | MemoryV2CommandFrame);
      return { ...reply, reqId };
    },
  };

  return { fake, client, frames };
}

describe("FakeMemory (1:1 MS-H contract fidelity)", () => {
  it("serves taxonomy fixtures and manages external source demo state", () => {
    const { fake } = createHarness("memory");
    const list = fake.handleCommand({ type: "memory_list_files", reqId: "1", clientRequestId: "1" });
    expect(list.ok).toBe(true);
    if (!list.ok) throw new Error("list failed");
    const files = list.value?.memoryFiles ?? [];
    expect(files.find((file) => file.path === "entities/dana.md")?.entityKind).toBe("person");
    expect(files.find((file) => file.path === "bots/main/tasks/open.md")?.kind).toBe("task");
    const external = fake.handleCommand({ type: "memory_external_sources", reqId: "2", clientRequestId: "2" });
    expect(external.ok && external.value?.memoryExternalSources?.sources.map((source) => source.state)).toEqual(["ready", "missing"]);
    const rejected = fake.handleCommand({ type: "memory_external_source_add", reqId: "3", clientRequestId: "3", path: "relative" });
    expect(!rejected.ok && rejected.error?.reason).toBe("external_source_not_absolute");
    const removed = fake.handleCommand({ type: "memory_external_source_remove", reqId: "4", clientRequestId: "4", sourceId: "notes" });
    expect(removed.ok && removed.value?.memoryExternalSources?.sources.map((source) => source.id)).toEqual(["missing"]);
  });
  it("serves exact MemoryStatusSnapshot, list/read frames, and settings updates in the memory scene", async () => {
    const { fake, client, frames } = createHarness("memory");
    fake.subscribe("sub-1");

    const initialFrame = frames.find((f) => f.type === "memory_status" && f.subId === "sub-1");
    expect(initialFrame?.type).toBe("memory_status");
    if (initialFrame?.type !== "memory_status") throw new Error("Expected memory_status");
    expect(initialFrame.status.enabled).toBe(true);
    expect(initialFrame.status.syncEnabled).toBe(true);
    expect(initialFrame.status.conflictCount).toBe(0);
    expect(initialFrame.status.sync.peers).toHaveLength(2);
    expect(initialFrame.status.indexState).toBe("ready");

    const list = expectSuccess(await memoryListFiles(client));
    const paths = list.map((f) => f.path);
    expect(paths).toContain("USER.md");
    expect(paths).toContain("MEMORY.md");
    expect(paths).toContain("TAXONOMY.md");
    expect(paths).toContain("projects/goat2.md");
    expect(paths).toContain("concepts/sync-safety.md");
    expect(paths).toContain("agent/preferences.md");
    expect(paths).toContain("people/alex.md");
    expect(paths).toContain("sites/github.md");
    expect(paths).toContain("episodic/2026-11-30-release.md");
    expect(paths).toContain("threads/memory-settings-review.md");
    expect(list.find((f) => f.path === "USER.md")?.kind).toBe("l1");
    expect(list.find((f) => f.path === "threads/memory-settings-review.md")?.synced).toBe(false);

    const filtered = expectSuccess(await memoryListFiles(client, { prefix: "projects/" }));
    expect(filtered.map((f) => f.path)).toEqual([
      "projects/38ad751d-d84f-4c55-9d1c-6f1b2a7e9c10.md",
      "projects/goat2.md",
    ]);
    // Like the real host, entries carry a human title and a one-line summary.
    expect(filtered[0]).toMatchObject({
      title: "메모리 리더 개선",
      summary: "읽기 화면은 사람 제목을 먼저 보여주고 파일 경로는 작게 둔다.",
    });
    expect(filtered[1]?.title).toBe("GOAT 2");

    const read = expectSuccess(await memoryReadFile(client, { path: "USER.md", includeHistory: true }));
    expect(read.kind).toBe("l1");
    expect(read.content).toContain("## History");
    expect(read.history?.length).toBeGreaterThan(0);
    expect(read.conflicts).toEqual([]);

    const beforePatch = frames.length;
    fake.applySettingsPatch({ memorySyncEnabled: false });
    const patched = frames.slice(beforePatch).find((f) => f.type === "memory_status");
    expect(patched?.type).toBe("memory_status");
    if (patched?.type === "memory_status") {
      expect(patched.status.syncEnabled).toBe(false);
      expect(patched.status.sync.enabled).toBe(false);
    }

    fake.unsubscribe("sub-1");
    const afterUnsub = frames.length;
    fake.applySettingsPatch({ memoryEnabled: false });
    expect(frames.slice(afterUnsub)).toHaveLength(0);
  });

  it("synchronizes HostSettings.{memoryEnabled,memorySyncEnabled} through FakeHost update_settings", async () => {
    const fakeHost = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-12-01T15:00:00Z" });
    fakeHost.enableMemoryScene("memory");
    const client = new HostClient(fakeHost, {
      outbox: memoryStorage(),
      cache: null,
      demo: "memory",
    });

    const settingsSeen: Array<HostSettings | null> = [];
    const unsubSettings = client.watchSettings((s) => settingsSeen.push(s));
    const statusSeen: boolean[] = [];
    const unsubMemory = client.watchMemoryStatus((f) => {
      if (f.status) statusSeen.push(f.status.syncEnabled);
    });

    await new Promise((resolve) => setTimeout(resolve, 25));
    expect(settingsSeen.at(-1)?.memoryEnabled).toBe(true);
    expect(settingsSeen.at(-1)?.memorySyncEnabled).toBe(true);

    const res = await updateMemorySettings(client, {
      memoryEnabled: false,
      memorySyncEnabled: false,
    });
    expect(res).toEqual({ ok: true, value: undefined });
    await new Promise((resolve) => setTimeout(resolve, 25));

    expect(settingsSeen.at(-1)?.memoryEnabled).toBe(false);
    expect(settingsSeen.at(-1)?.memorySyncEnabled).toBe(false);
    expect(statusSeen.at(-1)).toBe(false);

    unsubSettings();
    unsubMemory();
    client.close();
  });

  it("simulates a concurrent conflict once in memory-conflict and succeeds on retry with currentRevision", async () => {
    const { fake, client } = createHarness("memory-conflict");
    expect(fake.getStatus().conflictCount).toBe(1);

    const read = expectSuccess(await memoryReadFile(client, { path: "USER.md", includeHistory: false }));
    expect(read.conflicts).toEqual(["conflicts/user-md/1764598080000-0-mac-studio-desk.md"]);

    const firstWrite = expectSuccess(await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.revision,
      content: `${read.content}\n- My local preference update.`,
    }));
    if (firstWrite.status !== "conflict") {
      throw new Error("Expected conflict outcome on first write");
    }
    expect(firstWrite.currentRevision).not.toBe(read.revision);
    expect(firstWrite.currentContent).toContain("Mac Studio");

    const retryWrite = expectSuccess(await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: firstWrite.currentRevision,
      content: `${firstWrite.currentContent}\n- Merged local preference update.`,
    }));
    expect(retryWrite.status).toBe("ok");

    expectSuccess(await memoryForget(client, {
      path: "conflicts/user-md/1764598080000-0-mac-studio-desk.md",
    }));
    expect(fake.getStatus().conflictCount).toBe(0);
  });

  it("refuses growing writes in memory-full while allowing shortening and forgetting to reclaim space", async () => {
    const { fake, client } = createHarness("memory-full");
    expect(fake.getStatus().budget.filesBytes).toBe(MEMORY_FILES_HARD_BYTES);
    expect(fake.getStatus().budget.overHardCap).toBe(true);

    const read = expectSuccess(await memoryReadFile(client, { path: "projects/goat2.md", includeHistory: false }));

    const grow = await memoryWriteFile(client, {
      path: "projects/goat2.md",
      baseRevision: read.revision,
      content: `${read.content}\n${"Extra notes ".repeat(20)}`,
    });
    expect(grow).toEqual({
      ok: false,
      kind: "budget_full",
      message: "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    });

    const shorten = expectSuccess(await memoryWriteFile(client, {
      path: "projects/goat2.md",
      baseRevision: read.revision,
      content: "# GOAT 2\n- Shortened summary.\n",
      allowShrink: true,
    }));
    expect(shorten.status).toBe("ok");

    const forgot = expectSuccess(await memoryForget(client, {
      path: "episodic/2026-11-30-release.md",
    }));
    expect(forgot.removedFiles).toEqual(["episodic/2026-11-30-release.md"]);
    expect(fake.getStatus().budget.filesBytes).toBeLessThan(MEMORY_FILES_HARD_BYTES);

    const newFile = expectSuccess(await memoryWriteFile(client, {
      path: "projects/fresh.md",
      content: "# Fresh project notes\n- Now fits within budget.\n",
    }));
    expect(newFile.status).toBe("ok");
  });

  it("enforces secret refusal, per-file byte cap, and >4 KiB shrink gate", async () => {
    const { client } = createHarness("memory");
    const read = expectSuccess(await memoryReadFile(client, { path: "USER.md", includeHistory: false }));

    const write = (content: string) => memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.revision,
      content,
    });
    const secretWrite = await write("# Secret\n- token: sk-live-1234567890abcdef\n");
    expect(secretWrite.ok).toBe(false);
    if (!secretWrite.ok) expect(secretWrite.kind).toBe("secret_refused");

    const tooBig = await write("a".repeat(MEMORY_L1_FILE_MAX_BYTES + 1));
    expect(tooBig.ok).toBe(false);
    if (!tooBig.ok) expect(tooBig.kind).toBe("too_large");

    // Grow file above MEMORY_SHRINK_GATE_MIN_BYTES (4 KiB), then test >50% shrink refusal.
    const largeContent = `# Preferences\n${"x".repeat(MEMORY_SHRINK_GATE_MIN_BYTES + 1000)}\n`;
    const grow = expectSuccess(await write(largeContent));
    if (grow.status !== "ok") throw new Error("Expected ok write");

    const shrink = () => ({ path: "USER.md", baseRevision: grow.edit.revision, content: "# Tiny" });
    const shrinkAttempt = expectSuccess(await memoryWriteFile(client, shrink()));
    expect(shrinkAttempt.status).toBe("shrink_refused");
    if (shrinkAttempt.status === "shrink_refused") {
      expect(shrinkAttempt.dropPercent).toBeGreaterThan(50);
    }

    const confirmedShrink = expectSuccess(await memoryWriteFile(client, { ...shrink(), allowShrink: true }));
    expect(confirmedShrink.status).toBe("ok");
  });

  it("exercises all 7 peer states, building index, incomplete search, scoped search, forget, sync, compact, and rebuild in memory-sync-degraded", async () => {
    const { fake, client } = createHarness("memory-sync-degraded");
    const status = fake.getStatus();

    expect(status.budget.filesBytes).toBeGreaterThan(MEMORY_FILES_TARGET_BYTES);
    expect(status.budget.overTarget).toBe(true);
    expect(status.indexState).toBe("building");
    expect(status.sync.snapshotNeeded).toBe(true);
    expect(status.conflictCount).toBe(1);

    const states = new Set<MemorySyncPeerState>(status.sync.peers.map((peer) => peer.state));
    expect(states).toEqual(
      new Set<MemorySyncPeerState>([
        "caught_up",
        "idle",
        "connecting",
        "syncing",
        "snapshot_required",
        "error",
        "disabled",
      ]),
    );

    const search = expectSuccess(await memorySearch(client, { query: "Memory", limit: 2 }));
    expect(search.incomplete).toBe(true);
    expect(search.incompleteReasons).toContain("index_building");
    expect(search.incompleteReasons).toContain("result_cap");
    expect(search.hits).toHaveLength(2);
    expect(search.scannedFiles).toBeGreaterThan(2);

    const projectSearch = expectSuccess(await memorySearch(client, { query: "GOAT", scope: "project" }));
    expect(projectSearch.hits.every((h) => h.kind === "project")).toBe(true);

    const forgetLine = expectSuccess(await memoryForget(client, {
      path: "USER.md",
      sentence: "2026-11-30: Noted Mac Studio as the primary build machine.",
    }));
    expect(forgetLine.updatedFiles).toContain("USER.md");
    expect(forgetLine.scrubbedHistoryEntries).toBeGreaterThan(0);

    // OR-selector parity with goat2-memory forget.rs: sourceId scrubs live `src:<id>` lines & history.
    expectSuccess(await memoryWriteFile(client, {
      path: "concepts/source-test.md",
      content: [
        "# Source Test",
        "- Fact A (src:thread:t-9#m-1)",
        "- Fact B (src:thread:t-9#m-1)",
        "- Unrelated fact",
      ].join("\n"),
    }));
    expectSuccess(await memoryForget(client, {
      path: "concepts/source-test.md",
      sourceId: "thread:t-9#m-1",
    }));
    const afterSourceForget = expectSuccess(await memoryReadFile(client, {
      path: "concepts/source-test.md",
      includeHistory: true,
    }));
    expect(afterSourceForget.content).not.toContain("Fact A");
    expect(afterSourceForget.content).not.toContain("Fact B");
    expect(afterSourceForget.content).toContain("Unrelated fact");

    const syncRes = expectSuccess(await memorySyncNow(client));
    expect(syncRes.sync.peers.find((peer) => peer.name === "MacBook Air")?.state).toBe("caught_up");

    const beforeHistory = fake.getStatus().budget.historyBytes;
    const compactRes = expectSuccess(await memoryCompact(client));
    expect(compactRes.reclaimedBytes).toBeGreaterThan(0);
    expect(fake.getStatus().budget.historyBytes).toBeLessThan(beforeHistory);

    const rebuildRes = expectSuccess(await memoryRebuildIndex(client));
    expect(rebuildRes.indexState).toBe("ready");
    expect(rebuildRes.indexedFiles).toBeGreaterThan(0);
    expect(fake.getStatus().indexState).toBe("ready");
  });

  it("supports Memory v2 seed pages, status detail, dream/cancel, history runs, revert, remove, semantic actions, and effective prompt", async () => {
    const { fake, client } = createHarness("memory");
    const list = expectSuccess(await memoryListFiles(client));
    const paths = list.map((f) => f.path);
    expect(paths).toContain("machines/mac-studio.md");
    expect(paths).toContain("companies/lidge.md");
    expect(paths).toContain("bots/main/MEMORY.md");
    expect(paths).toContain("episodic/2026-12-01/macbook-pro-main.md");

    const detail = readMemoryStatusDetail(fake.getStatus());
    expect(detail.memoryRootPath).toBe("/Users/demo/.goat/memory");
    expect(detail.episodicRetention).toBe("90d");
    expect(detail.semantic.state).toBe("ready_warm");
    expect(detail.dreamPendingSessions).toBe(7);

    fake.setDreamStageForTest("consolidate");
    fake.setHasGitDirForTest(true);
    expect(readMemoryStatusDetail(fake.getStatus()).dreamStage).toBe("consolidate");
    expect(readMemoryStatusDetail(fake.getStatus()).hasGitDir).toBe(true);

    expect(await memoryCancelDream(client)).toEqual({ ok: true, value: undefined });
    expect(readMemoryStatusDetail(fake.getStatus()).dreamStage).toBeNull();

    const dryDream = expectSuccess(await memoryDreamNow(client, { dryRun: true }));
    expect(dryDream.status).toBe("completed");
    expect(dryDream.factsWritten).toBe(0);
    expect(readMemoryStatusDetail(fake.getStatus()).dreamPendingSessions).toBe(7);

    const realDream = expectSuccess(await memoryDreamNow(client, { dryRun: false }));
    expect(realDream.status).toBe("completed");
    expect(realDream.runId).toBeTruthy();
    expect(readMemoryStatusDetail(fake.getStatus()).dreamPendingSessions).toBe(0);

    // History runs + revert of seeded dream run restores pre-image
    const runs = expectSuccess(await memoryListHistoryRuns(client, { kind: "dreaming" }));
    expect(runs.some((r) => r.runId === "run-dream-20261202-01")).toBe(true);
    const reverted = expectSuccess(await memoryRevertRun(client, { runId: "run-dream-20261202-01" }));
    expect(reverted.restoredFiles).toEqual(["machines/mac-studio.md"]);
    const afterRevert = expectSuccess(await memoryReadFile(client, { path: "machines/mac-studio.md" }));
    expect(afterRevert.content).toContain("Primary build machine on local network.");

    // Remove file is revertible (unlike Permanent Forget)
    const removed = expectSuccess(await memoryRemoveFile(client, { path: "companies/lidge.md" }));
    if (!removed.runId) throw new Error("Expected remove runId");
    const missing = await memoryReadFile(client, { path: "companies/lidge.md" });
    expect(missing.ok).toBe(false);

    expectSuccess(await memoryRevertRun(client, { runId: removed.runId }));
    expectSuccess(await memoryReadFile(client, { path: "companies/lidge.md" }));

    // Semantic actions & v2 settings patch
    const unloaded = expectSuccess(await memorySemanticAction(client, { action: "unload" }));
    expect(unloaded.state).toBe("ready_unloaded");

    const rebuilt = expectSuccess(await memorySemanticAction(client, { action: "rebuild" }));
    expect(rebuilt.staleFiles).toBe(0);

    fake.applySettingsPatch({
      memoryEpisodicRetention: "30d",
      memoryDreamEnabled: false,
      memoryDreamRequireL1Approval: false,
      memorySemanticEnabled: false,
    });
    const patchedDetail = readMemoryStatusDetail(fake.getStatus());
    expect(patchedDetail.episodicRetention).toBe("30d");
    expect(patchedDetail.dreamEnabled).toBe(false);
    expect(patchedDetail.semantic.state).toBe("disabled");

    // Effective prompt preview respects bot isolation
    const sharedPrompt = expectSuccess(await memoryEffectivePrompt(client, { botId: "main" }));
    expect(sharedPrompt.excludeSharedMemory).toBe(false);
    expect(sharedPrompt.slots.find((s) => s.slot === "user")?.included).toBe(true);
    expect(sharedPrompt.slots.find((s) => s.slot === "bot")?.included).toBe(true);
    expect(sharedPrompt.slots.find((s) => s.slot === "taxonomy")?.included).toBe(false);

    fake.setBotExclusionForTest("main", true);
    const isolatedPrompt = expectSuccess(await memoryEffectivePrompt(client, { botId: "main" }));
    expect(isolatedPrompt.excludeSharedMemory).toBe(true);
    expect(isolatedPrompt.slots.find((s) => s.slot === "user")?.included).toBe(false);
    expect(isolatedPrompt.slots.find((s) => s.slot === "bot")?.included).toBe(true);
  });
});
