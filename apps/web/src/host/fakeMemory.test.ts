import { describe, expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { FakeMemory, type MemoryCommandFrame, type MemorySceneKind } from "./fakeMemory.ts";
import {
  MEMORY_FILES_HARD_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_FILE_MAX_BYTES,
  MEMORY_SHRINK_GATE_MIN_BYTES,
  memoryCompact,
  memoryForget,
  memoryListFiles,
  memoryReadFile,
  memoryRebuildIndex,
  memorySearch,
  memorySyncNow,
  memoryWriteFile,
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
      if (!isMemoryCommandBody(body)) {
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
      } as MemoryCommandFrame);
      return { ...reply, reqId };
    },
  };

  return { fake, client, frames };
}

describe("FakeMemory (1:1 MS-H contract fidelity)", () => {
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
      expect(filtered.value.map((f) => f.path)).toEqual(["projects/goat2.md"]);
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
});
