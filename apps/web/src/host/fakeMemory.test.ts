import { describe, expect, it } from "vitest";
import { FakeMemory, type MemorySceneKind } from "./fakeMemory.ts";
import {
  MEMORY_FILES_BUDGET_BYTES,
  MEMORY_FILES_TARGET_BYTES,
  MEMORY_L1_CAP_BYTES,
  memoryCompact,
  memoryForget,
  memoryListFiles,
  memoryReadFile,
  memoryRebuildIndex,
  memorySearch,
  memorySyncNow,
  memoryWriteFile,
  type MemoryClientLike,
  type MemoryPeerState,
  type MemoryStatus,
} from "./memory.ts";
import type { CommandBody, CommandResult } from "./wire.ts";

interface EmittedFrame {
  readonly type: string;
  readonly reqId?: string;
  readonly subId?: string;
  readonly status?: MemoryStatus;
}

function createHarness(kind: MemorySceneKind) {
  const frames: EmittedFrame[] = [];
  let tick = 0;
  let reqSeq = 0;
  const now = () => {
    tick += 1;
    const sec = String(tick).padStart(2, "0");
    return `2026-12-01T15:00:${sec}Z`;
  };
  const fake = new FakeMemory(kind, {
    emit: (frame) => {
      frames.push(frame as EmittedFrame);
    },
    now,
  });

  const client: MemoryClientLike = {
    async command(body: CommandBody): Promise<CommandResult> {
      const reqId = `req-${++reqSeq}`;
      const before = frames.length;
      const handled = fake.handleCommand({
        ...(body as unknown as Record<string, unknown>),
        type: (body as unknown as { type: string }).type,
        reqId,
      });
      if (!handled) {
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
      const reply = frames
        .slice(before)
        .find((frame) => frame.type === "command_result" && frame.reqId === reqId);
      if (!reply) {
        throw new Error(`Missing command_result for ${reqId}`);
      }
      return reply as unknown as CommandResult;
    },
  };

  return { fake, client, frames };
}

describe("FakeMemory", () => {
  it("serves rich healthy fixtures, subscriptions, settings patches, and list/read commands in the memory scene", async () => {
    const { fake, client, frames } = createHarness("memory");
    fake.subscribe("sub-1");

    const initialFrame = frames.find((f) => f.type === "memory_status" && f.subId === "sub-1");
    expect(initialFrame?.status?.enabled).toBe(true);
    expect(initialFrame?.status?.syncEnabled).toBe(true);
    expect(initialFrame?.status?.conflicts).toBe(0);
    expect(initialFrame?.status?.peers).toHaveLength(2);
    expect(initialFrame?.status?.index.state).toBe("ready");

    const list = await memoryListFiles(client);
    expect(list.ok).toBe(true);
    if (list.ok) {
      const paths = list.value.files.map((f) => f.path);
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
    }

    const filtered = await memoryListFiles(client, { prefix: "projects/" });
    expect(filtered.ok).toBe(true);
    if (filtered.ok) {
      expect(filtered.value.files.map((f) => f.path)).toEqual(["projects/goat2.md"]);
    }

    const read = await memoryReadFile(client, { path: "USER.md", history: true });
    expect(read.ok).toBe(true);
    if (read.ok) {
      expect(read.value.content).toContain("## History");
      expect(read.value.history?.length).toBeGreaterThan(0);
    }

    const beforePatch = frames.length;
    fake.applySettingsPatch({ memorySyncEnabled: false });
    const patched = frames.slice(beforePatch).find((f) => f.type === "memory_status");
    expect(patched?.status?.syncEnabled).toBe(false);

    // Unsubscribed ids do not receive further updates.
    fake.unsubscribe("sub-1");
    const afterUnsub = frames.length;
    fake.applySettingsPatch({ memoryEnabled: false });
    expect(frames.slice(afterUnsub)).toHaveLength(0);
  });

  it("simulates a concurrent conflict once in memory-conflict and succeeds on retry with currentRevision", async () => {
    const { fake, client } = createHarness("memory-conflict");
    expect(fake.getStatus().conflicts).toBe(1);

    const read = await memoryReadFile(client, { path: "USER.md", history: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;

    const firstWrite = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: `${read.value.content}\n- My local preference update.`,
    });
    expect(firstWrite.ok).toBe(true);
    if (!firstWrite.ok || firstWrite.value.status !== "conflict") {
      throw new Error("Expected conflict outcome on first write");
    }
    expect(firstWrite.value.currentUpdatedBy).toBe("Mac Studio");
    expect(firstWrite.value.currentRevision).not.toBe(read.value.revision);

    const retryWrite = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: firstWrite.value.currentRevision,
      content: `${firstWrite.value.currentContent}\n- Merged local preference update.`,
    });
    expect(retryWrite.ok).toBe(true);
    if (retryWrite.ok) {
      expect(retryWrite.value.status).toBe("ok");
    }

    // Forgetting the conflict file clears the conflict count.
    const forget = await memoryForget(client, {
      kind: "file",
      path: "conflicts/USER.md.conflict-mac-studio.md",
    });
    expect(forget.ok).toBe(true);
    expect(fake.getStatus().conflicts).toBe(0);
  });

  it("refuses growing writes in memory-full while allowing shortening and forgetting to reclaim space", async () => {
    const { fake, client } = createHarness("memory-full");
    expect(fake.getStatus().files.bytes).toBe(MEMORY_FILES_BUDGET_BYTES);

    const read = await memoryReadFile(client, { path: "projects/goat2.md", history: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;

    // Growing write fails with budget_full.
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

    // Shortening an existing file succeeds (with allowShrink if < 50%).
    const shorten = await memoryWriteFile(client, {
      path: "projects/goat2.md",
      baseRevision: read.value.revision,
      content: "# GOAT 2\n- Shortened summary.\n",
      allowShrink: true,
    });
    expect(shorten.ok).toBe(true);
    if (shorten.ok) expect(shorten.value.status).toBe("ok");

    // Forgetting always succeeds and brings total bytes well below budget so new writes work.
    const forgot = await memoryForget(client, {
      kind: "file",
      path: "episodic/2026-11-30-release.md",
    });
    expect(forgot.ok).toBe(true);
    if (forgot.ok) expect(forgot.value.removed).toBe(1);
    expect(fake.getStatus().files.bytes).toBeLessThan(MEMORY_FILES_BUDGET_BYTES);

    const newFile = await memoryWriteFile(client, {
      path: "projects/fresh.md",
      baseRevision: "",
      content: "# Fresh project notes\n- Now fits within budget.\n",
    });
    expect(newFile.ok).toBe(true);
    if (newFile.ok) expect(newFile.value.status).toBe("ok");
  });

  it("enforces per-file byte cap and shrink confirmation gate", async () => {
    const { client } = createHarness("memory");
    const read = await memoryReadFile(client, { path: "USER.md", history: false });
    expect(read.ok).toBe(true);
    if (!read.ok) return;

    const tooBig = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: "a".repeat(MEMORY_L1_CAP_BYTES + 1),
    });
    expect(tooBig.ok).toBe(false);
    if (!tooBig.ok) expect(tooBig.kind).toBe("too_large");

    const shrinkAttempt = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: "# Tiny",
    });
    expect(shrinkAttempt.ok).toBe(true);
    if (shrinkAttempt.ok) {
      expect(shrinkAttempt.value.status).toBe("shrink_confirmation_required");
    }

    const confirmedShrink = await memoryWriteFile(client, {
      path: "USER.md",
      baseRevision: read.value.revision,
      content: "# Tiny",
      allowShrink: true,
    });
    expect(confirmedShrink.ok).toBe(true);
    if (confirmedShrink.ok) {
      expect(confirmedShrink.value.status).toBe("ok");
    }
  });

  it("exercises all 6 peer states, building index, incomplete search, pagination, forget modes, sync, compact, and rebuild in memory-sync-degraded", async () => {
    const { fake, client } = createHarness("memory-sync-degraded");
    const status = fake.getStatus();

    expect(status.files.bytes).toBeGreaterThan(MEMORY_FILES_TARGET_BYTES);
    expect(status.index.state).toBe("building");
    expect(status.index.progress).toEqual({ done: 42, total: 120 });
    expect(status.journal.snapshotNeeded).toBe(true);
    expect(status.journal.pendingOps).toBe(19);
    expect(status.conflicts).toBe(1);

    const states = new Set<MemoryPeerState>(status.peers.map((peer) => peer.state));
    expect(states).toEqual(
      new Set<MemoryPeerState>([
        "in_sync",
        "catching_up",
        "offline",
        "needs_snapshot",
        "refused",
        "departed",
      ]),
    );

    // Search reports incomplete while index is building and paginates with cursor.
    const page1 = await memorySearch(client, { query: "Memory", limit: 2 });
    expect(page1.ok).toBe(true);
    if (!page1.ok) return;
    expect(page1.value.incomplete).toBe(true);
    expect(page1.value.incompleteReasons).toEqual(["index_building"]);
    expect(page1.value.hits).toHaveLength(2);
    expect(page1.value.nextCursor).toBe("2");
    expect(page1.value.relatedThreads.length).toBeGreaterThan(0);

    const page2 = await memorySearch(client, {
      query: "Memory",
      limit: 2,
      cursor: page1.value.nextCursor ?? "2",
    });
    expect(page2.ok).toBe(true);
    if (page2.ok) {
      expect(page2.value.hits.length).toBeGreaterThan(0);
      expect(page2.value.hits[0]?.path).not.toBe(page1.value.hits[0]?.path);
    }

    // Forget a history line from USER.md.
    const forgetLine = await memoryForget(client, {
      kind: "history_line",
      path: "USER.md",
      lineText: "2026-11-30: Noted Mac Studio as the primary build machine.",
      entryId: "hist-user-2",
    });
    expect(forgetLine.ok).toBe(true);
    if (forgetLine.ok) expect(forgetLine.value.removed).toBeGreaterThan(0);

    // Forget by query skips L1 files.
    const forgetQuery = await memoryForget(client, { kind: "query", query: "Alex" });
    expect(forgetQuery.ok).toBe(true);
    if (forgetQuery.ok) expect(forgetQuery.value.removed).toBe(1);

    // Sync now catches up catching_up peers and clears pendingOps.
    const syncRes = await memorySyncNow(client);
    expect(syncRes).toEqual({ ok: true, value: { started: true } });
    expect(fake.getStatus().journal.pendingOps).toBe(0);
    expect(
      fake.getStatus().peers.find((peer) => peer.name === "MacBook Air")?.state,
    ).toBe("in_sync");

    // Compact frees history and sync queue bytes.
    const beforeHistory = fake.getStatus().history.bytes;
    const compactRes = await memoryCompact(client);
    expect(compactRes.ok).toBe(true);
    if (compactRes.ok) expect(compactRes.value.freedBytes).toBeGreaterThan(0);
    expect(fake.getStatus().history.bytes).toBeLessThan(beforeHistory);

    // Rebuild advances building index until ready.
    await memoryRebuildIndex(client);
    await memoryRebuildIndex(client);
    expect(fake.getStatus().index.state).toBe("ready");
    expect(fake.getStatus().index.progress).toBeNull();

    // Unhandled command returns false.
    expect(fake.handleCommand({ type: "something_else", reqId: "req-99" })).toBe(false);
  });
});
