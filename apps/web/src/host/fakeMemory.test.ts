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
  type MemorySyncPeerState,
} from "./memory.ts";
import type { CommandBody, CommandResult, HostFrame, HostSettings } from "./wire.ts";

function isMemoryCommandBody(body: CommandBody): body is CommandBody<MemoryCommandFrame["type"]> {
  return (
    body.type === "memory_list_files" ||
    body.type === "memory_read_file" ||
    body.type === "memory_write_file" ||
    body.type === "memory_search" ||
    body.type === "memory_forget" ||
    body.type === "memory_sync_now" ||
    body.type === "memory_compact" ||
    body.type === "memory_rebuild_index"
  );
}

function isMemoryV2CommandType(type: string): boolean {
  return (
    type === "memory_dream_now" ||
    type === "memory_cancel_dream" ||
    type === "memory_list_history_runs" ||
    type === "memory_revert_run" ||
    type === "memory_semantic_action" ||
    type === "memory_effective_prompt" ||
    type === "memory_remove_file"
  );
}

function createHarness(kind: MemorySceneKind) {
  const frames: HostFrame[] = [];
  let tick = 0;
  let reqSeq = 0;
  const now = () => {
    tick += 1;
    const sec = String(tick).padStart(2, "0");
    return `2026-12-01T15:00:${sec}Z`;
  };
  const fake = new FakeMemory(kind, {
    emit: (frame) => {
      frames.push(frame);
    },
    now,
  });

  const client: MemoryClientLike = {
    async command<T extends CommandBody>(body: T): Promise<CommandResult> {
      const reqId = `req-${++reqSeq}`;
      const clientRequestId = `creq-${reqSeq}`;
      const rawType = (body as unknown as { type: string }).type;
      if (!isMemoryCommandBody(body) && !isMemoryV2CommandType(rawType)) {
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

    const list = await memoryListFiles(client);
    expect(list.ok).toBe(true);
    if (list.ok) {
      const paths = list.value.map((f) => f.path);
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
      expect(list.value.find((f) => f.path === "USER.md")?.kind).toBe("l1");
      expect(list.value.find((f) => f.path === "threads/memory-settings-review.md")?.synced).toBe(false);
    }

    const filtered = await memoryListFiles(client, { prefix: "projects/" });
    expect(filtered.ok).toBe(true);
    if (filtered.ok) {
      expect(filtered.value.map((f) => f.path)).toEqual([
        "projects/38ad751d-d84f-4c55-9d1c-6f1b2a7e9c10.md",
        "projects/goat2.md",
      ]);
      // Like the real host, entries carry a human title and a one-line summary.
      expect(filtered.value[0]).toMatchObject({
        title: "메모리 리더 개선",
        summary: "읽기 화면은 사람 제목을 먼저 보여주고 파일 경로는 작게 둔다.",
      });
      expect(filtered.value[1]?.title).toBe("GOAT 2");
    }

    const read = await memoryReadFile(client, { path: "USER.md", includeHistory: true });
    expect(read.ok).toBe(true);
    if (read.ok) {
      expect(read.value.kind).toBe("l1");
      expect(read.value.content).toContain("## History");
      expect(read.value.history?.length).toBeGreaterThan(0);
      expect(read.value.conflicts).toEqual([]);
    }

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

    const read = await memoryReadFile(client, { path: "USER.md", includeHistory: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;
    expect(read.value.conflicts).toEqual(["conflicts/user-md/1764598080000-0-mac-studio-desk.md"]);

    const firstWrite = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: `${read.value.content}\n- My local preference update.`,
    });
    expect(firstWrite.ok).toBe(true);
    if (!firstWrite.ok || firstWrite.value.status !== "conflict") {
      throw new Error("Expected conflict outcome on first write");
    }
    expect(firstWrite.value.currentRevision).not.toBe(read.value.revision);
    expect(firstWrite.value.currentContent).toContain("Mac Studio");

    const retryWrite = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: firstWrite.value.currentRevision,
      content: `${firstWrite.value.currentContent}\n- Merged local preference update.`,
    });
    expect(retryWrite.ok).toBe(true);
    if (retryWrite.ok) {
      expect(retryWrite.value.status).toBe("ok");
    }

    const forget = await memoryForget(client, {
      path: "conflicts/user-md/1764598080000-0-mac-studio-desk.md",
    });
    expect(forget.ok).toBe(true);
    expect(fake.getStatus().conflictCount).toBe(0);
  });

  it("refuses growing writes in memory-full while allowing shortening and forgetting to reclaim space", async () => {
    const { fake, client } = createHarness("memory-full");
    expect(fake.getStatus().budget.filesBytes).toBe(MEMORY_FILES_HARD_BYTES);
    expect(fake.getStatus().budget.overHardCap).toBe(true);

    const read = await memoryReadFile(client, { path: "projects/goat2.md", includeHistory: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;

    const grow = await memoryWriteFile(client, {
      path: "projects/goat2.md",
      baseRevision: read.value.revision,
      content: `${read.value.content}\n${"Extra notes ".repeat(20)}`,
    });
    expect(grow).toEqual({
      ok: false,
      kind: "budget_full",
      message: "Memory is full. Forget items or shorten pages to save more. Forgetting always works.",
    });

    const shorten = await memoryWriteFile(client, {
      path: "projects/goat2.md",
      baseRevision: read.value.revision,
      content: "# GOAT 2\n- Shortened summary.\n",
      allowShrink: true,
    });
    expect(shorten.ok).toBe(true);
    if (shorten.ok) expect(shorten.value.status).toBe("ok");

    const forgot = await memoryForget(client, {
      path: "episodic/2026-11-30-release.md",
    });
    expect(forgot.ok).toBe(true);
    if (forgot.ok) expect(forgot.value.removedFiles).toEqual(["episodic/2026-11-30-release.md"]);
    expect(fake.getStatus().budget.filesBytes).toBeLessThan(MEMORY_FILES_HARD_BYTES);

    const newFile = await memoryWriteFile(client, {
      path: "projects/fresh.md",
      content: "# Fresh project notes\n- Now fits within budget.\n",
    });
    expect(newFile.ok).toBe(true);
    if (newFile.ok) expect(newFile.value.status).toBe("ok");
  });

  it("enforces secret refusal, per-file byte cap, and >4 KiB shrink gate", async () => {
    const { client } = createHarness("memory");
    const read = await memoryReadFile(client, { path: "USER.md", includeHistory: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;

    const secretWrite = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: "# Secret\n- token: sk-live-1234567890abcdef\n",
    });
    expect(secretWrite.ok).toBe(false);
    if (!secretWrite.ok) expect(secretWrite.kind).toBe("secret_refused");

    const tooBig = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: "a".repeat(MEMORY_L1_FILE_MAX_BYTES + 1),
    });
    expect(tooBig.ok).toBe(false);
    if (!tooBig.ok) expect(tooBig.kind).toBe("too_large");

    // Grow file above MEMORY_SHRINK_GATE_MIN_BYTES (4 KiB), then test >50% shrink refusal.
    const largeContent = `# Preferences\n${"x".repeat(MEMORY_SHRINK_GATE_MIN_BYTES + 1000)}\n`;
    const grow = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: largeContent,
    });
    expect(grow.ok).toBe(true);
    if (!grow.ok || grow.value.status !== "ok") throw new Error("Expected ok write");

    const shrinkAttempt = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: grow.value.edit.revision,
      content: "# Tiny",
    });
    expect(shrinkAttempt.ok).toBe(true);
    if (shrinkAttempt.ok) {
      expect(shrinkAttempt.value.status).toBe("shrink_refused");
      if (shrinkAttempt.value.status === "shrink_refused") {
        expect(shrinkAttempt.value.dropPercent).toBeGreaterThan(50);
      }
    }

    const confirmedShrink = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: grow.value.edit.revision,
      content: "# Tiny",
      allowShrink: true,
    });
    expect(confirmedShrink.ok).toBe(true);
    if (confirmedShrink.ok) {
      expect(confirmedShrink.value.status).toBe("ok");
    }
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

    const search = await memorySearch(client, { query: "Memory", limit: 2 });
    expect(search.ok).toBe(true);
    if (!search.ok) return;
    expect(search.value.incomplete).toBe(true);
    expect(search.value.incompleteReasons).toContain("index_building");
    expect(search.value.incompleteReasons).toContain("result_cap");
    expect(search.value.hits).toHaveLength(2);
    expect(search.value.scannedFiles).toBeGreaterThan(2);

    const projectSearch = await memorySearch(client, { query: "GOAT", scope: "project" });
    expect(projectSearch.ok).toBe(true);
    if (projectSearch.ok) {
      expect(projectSearch.value.hits.every((h) => h.kind === "project")).toBe(true);
    }

    const forgetLine = await memoryForget(client, {
      path: "USER.md",
      sentence: "2026-11-30: Noted Mac Studio as the primary build machine.",
    });
    expect(forgetLine.ok).toBe(true);
    if (forgetLine.ok) {
      expect(forgetLine.value.updatedFiles).toContain("USER.md");
      expect(forgetLine.value.scrubbedHistoryEntries).toBeGreaterThan(0);
    }

    // OR-selector parity with goat2-memory forget.rs: sourceId scrubs live `src:<id>` lines & history.
    const writeWithSource = await memoryWriteFile(client, {
      path: "concepts/source-test.md",
      content: [
        "# Source Test",
        "- Fact A (src:thread:t-9#m-1)",
        "- Fact B (src:thread:t-9#m-1)",
        "- Unrelated fact",
      ].join("\n"),
    });
    expect(writeWithSource.ok).toBe(true);
    const forgetSource = await memoryForget(client, {
      path: "concepts/source-test.md",
      sourceId: "thread:t-9#m-1",
    });
    expect(forgetSource.ok).toBe(true);
    const afterSourceForget = await memoryReadFile(client, {
      path: "concepts/source-test.md",
      includeHistory: true,
    });
    expect(afterSourceForget.ok).toBe(true);
    if (afterSourceForget.ok) {
      expect(afterSourceForget.value.content).not.toContain("Fact A");
      expect(afterSourceForget.value.content).not.toContain("Fact B");
      expect(afterSourceForget.value.content).toContain("Unrelated fact");
    }

    const syncRes = await memorySyncNow(client);
    expect(syncRes.ok).toBe(true);
    if (syncRes.ok) {
      expect(
        syncRes.value.sync.peers.find((peer) => peer.name === "MacBook Air")?.state,
      ).toBe("caught_up");
    }

    const beforeHistory = fake.getStatus().budget.historyBytes;
    const compactRes = await memoryCompact(client);
    expect(compactRes.ok).toBe(true);
    if (compactRes.ok) expect(compactRes.value.reclaimedBytes).toBeGreaterThan(0);
    expect(fake.getStatus().budget.historyBytes).toBeLessThan(beforeHistory);

    const rebuildRes = await memoryRebuildIndex(client);
    expect(rebuildRes.ok).toBe(true);
    if (rebuildRes.ok) {
      expect(rebuildRes.value.indexState).toBe("ready");
      expect(rebuildRes.value.indexedFiles).toBeGreaterThan(0);
    }
    expect(fake.getStatus().indexState).toBe("ready");
  });

  it("supports Memory v2 seed pages, status detail, dream/cancel, history runs, revert, remove, semantic actions, and effective prompt", async () => {
    const { fake, client } = createHarness("memory");
    const list = await memoryListFiles(client);
    expect(list.ok).toBe(true);
    if (list.ok) {
      const paths = list.value.map((f) => f.path);
      expect(paths).toContain("machines/mac-studio.md");
      expect(paths).toContain("companies/lidge.md");
      expect(paths).toContain("bots/main/MEMORY.md");
      expect(paths).toContain("episodic/2026-12-01/macbook-pro-main.md");
    }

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

    const dryDream = await memoryDreamNow(client, { dryRun: true });
    expect(dryDream.ok).toBe(true);
    if (dryDream.ok) {
      expect(dryDream.value.status).toBe("completed");
      expect(dryDream.value.factsWritten).toBe(0);
    }
    expect(readMemoryStatusDetail(fake.getStatus()).dreamPendingSessions).toBe(7);

    const realDream = await memoryDreamNow(client, { dryRun: false });
    expect(realDream.ok).toBe(true);
    if (realDream.ok) {
      expect(realDream.value.status).toBe("completed");
      expect(realDream.value.runId).toBeTruthy();
    }
    expect(readMemoryStatusDetail(fake.getStatus()).dreamPendingSessions).toBe(0);

    // History runs + revert of seeded dream run restores pre-image
    const runs = await memoryListHistoryRuns(client, { kind: "dreaming" });
    expect(runs.ok).toBe(true);
    if (runs.ok) {
      expect(runs.value.some((r) => r.runId === "run-dream-20261202-01")).toBe(true);
    }
    const reverted = await memoryRevertRun(client, { runId: "run-dream-20261202-01" });
    expect(reverted.ok).toBe(true);
    if (reverted.ok) {
      expect(reverted.value.restoredFiles).toEqual(["machines/mac-studio.md"]);
    }
    const afterRevert = await memoryReadFile(client, { path: "machines/mac-studio.md" });
    expect(afterRevert.ok).toBe(true);
    if (afterRevert.ok) expect(afterRevert.value.content).toContain("Primary build machine on local network.");

    // Remove file is revertible (unlike Permanent Forget)
    const removed = await memoryRemoveFile(client, { path: "companies/lidge.md" });
    expect(removed.ok).toBe(true);
    if (!removed.ok || !removed.value.runId) throw new Error("Expected remove runId");
    const missing = await memoryReadFile(client, { path: "companies/lidge.md" });
    expect(missing.ok).toBe(false);

    const restoreRemoved = await memoryRevertRun(client, { runId: removed.value.runId });
    expect(restoreRemoved.ok).toBe(true);
    const restoredDoc = await memoryReadFile(client, { path: "companies/lidge.md" });
    expect(restoredDoc.ok).toBe(true);

    // Semantic actions & v2 settings patch
    const unloaded = await memorySemanticAction(client, { action: "unload" });
    expect(unloaded.ok).toBe(true);
    if (unloaded.ok) expect(unloaded.value.state).toBe("ready_unloaded");

    const rebuilt = await memorySemanticAction(client, { action: "rebuild" });
    expect(rebuilt.ok).toBe(true);
    if (rebuilt.ok) expect(rebuilt.value.staleFiles).toBe(0);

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
    const sharedPrompt = await memoryEffectivePrompt(client, { botId: "main" });
    expect(sharedPrompt.ok).toBe(true);
    if (sharedPrompt.ok) {
      expect(sharedPrompt.value.excludeSharedMemory).toBe(false);
      expect(sharedPrompt.value.slots.find((s) => s.slot === "user")?.included).toBe(true);
      expect(sharedPrompt.value.slots.find((s) => s.slot === "bot")?.included).toBe(true);
      expect(sharedPrompt.value.slots.find((s) => s.slot === "taxonomy")?.included).toBe(false);
    }

    fake.setBotExclusionForTest("main", true);
    const isolatedPrompt = await memoryEffectivePrompt(client, { botId: "main" });
    expect(isolatedPrompt.ok).toBe(true);
    if (isolatedPrompt.ok) {
      expect(isolatedPrompt.value.excludeSharedMemory).toBe(true);
      expect(isolatedPrompt.value.slots.find((s) => s.slot === "user")?.included).toBe(false);
      expect(isolatedPrompt.value.slots.find((s) => s.slot === "bot")?.included).toBe(true);
    }
  });
});
