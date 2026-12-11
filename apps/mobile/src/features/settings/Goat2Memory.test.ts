// @effect-diagnostics nodeBuiltinImport:off - verifies the live route contract from source.
import * as fs from "node:fs";
import * as path from "node:path";
import { GOAT2_MEMORY_METHODS, type MemoryStatusSnapshot } from "@goat2/client/memory";
import type { Goat2MemoryClient } from "../../connection/goat2RuntimeBridge";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { describe, expect, it, vi } from "vite-plus/test";

import { loadGoat2MemorySnapshot, removeGoat2MemoryWithUndo, undoGoat2MemoryRemove, watchGoat2MemorySnapshots, withGoat2MemoryHistory, toGoat2MemoryFileItem } from "./Goat2Memory";

const status: MemoryStatusSnapshot = {
  enabled: true,
  syncEnabled: true,
  deviceId: "device-1",
  fileCount: 1,
  conflictCount: 0,
  tombstoneCount: 0,
  indexState: "ready",
  budget: {
    filesBytes: 120,
    filesTargetBytes: 1024,
    filesHardBytes: 2048,
    historyBytes: 64,
    indexBytes: 32,
    syncJournalBytes: 16,
    syncJournalTargetBytes: 128,
    syncJournalHardBytes: 256,
    inboxOps: 0,
    inboxBytes: 0,
    overTarget: false,
    overHardCap: false,
  },
  sync: { enabled: true, protocolVersion: 1, localSeq: 1, journalOps: 1, journalBytes: 16, inboxOps: 0, snapshotNeeded: false, peers: [] },
  updatedAt: "2026-12-02T00:00:00Z",
};

function client(overrides: Partial<Goat2MemoryClient> = {}): Goat2MemoryClient {
  return {
    "goat2.memory.externalSources": () => Effect.succeed({ sources: [] }),
    [GOAT2_MEMORY_METHODS.status]: () => Stream.succeed(status),
    [GOAT2_MEMORY_METHODS.listFiles]: () => Effect.succeed([{
      path: "USER.md", kind: "l1", bytes: 12, revision: "r1", updatedAt: "2026-12-02T00:00:00Z",
      synced: true, virtualMerged: false, hasConflict: false,
    }]),
    [GOAT2_MEMORY_METHODS.readFile]: () => Effect.succeed({
      path: "USER.md", kind: "l1", content: "Likes tea", revision: "r1", bytes: 12,
      updatedAt: "2026-12-02T00:00:00Z", synced: true, virtualMerged: false,
      history: [{ revision: "r0", at: "2026-12-01T00:00:00Z", actor: "ui", content: "Likes coffee" }],
      conflicts: [],
    }),
    [GOAT2_MEMORY_METHODS.listHistoryRuns]: () => Effect.succeed([{
      runId: "run-1", kind: "edit", at: "2026-12-02T00:00:00Z", actor: "ui", deviceId: "device-1",
      summary: "Edited USER.md", revertible: true,
      files: [{ pageId: "USER.md", path: "USER.md", unifiedDiff: "+Likes tea", factsAdded: 1, factsMovedToHistory: 0, factsRemoved: 0 }],
    }]),
    [GOAT2_MEMORY_METHODS.effectivePrompt]: () => Effect.succeed({
      excludeSharedMemory: false, l1Hash: "hash", rendered: "Likes tea",
      slots: [{ slot: "User Profile", path: "USER.md", charsUsed: 9, charsBudget: 2000, truncatedChars: 0, included: true }],
    }),
    ...overrides,
  } as unknown as Goat2MemoryClient;
}

describe("GOAT 2 mobile Memory adapter", () => {
  it("places taxonomy and legacy pages together while keeping private pages under bots", () => {
    const entry = { bytes: 1, revision: "r", updatedAt: "2026-12-12", synced: true, virtualMerged: false, hasConflict: false };
    const cases = [
      ["entities/a.md", "entity", "people"], ["people/a.md", "people", "people"],
      ["companies/a.md", "company", "people"], ["work/a.md", "work", "projects"],
      ["playbooks/a.md", "playbook", "agent"], ["tasks/open.md", "task", "tasks"],
      ["bots/b/entities/a.md", "entity", "bots"],
    ] as const;
    for (const [path, kind, group] of cases) {
      const result = toGoat2MemoryFileItem({ ...entry, path, kind, entityKind: "person" });
      expect(result.group).toBe(group);
      if (path.startsWith("bots/")) expect(result.botId).toBe("b");
      if (kind === "entity") expect(result.entityKind).toBe("person");
    }
  });
  it("keeps source listing failure separate from the rest of the snapshot", async () => {
    const failing = client({ "goat2.memory.externalSources": (() => Effect.fail(new Error("offline"))) as never });
    const result = await Effect.runPromise(loadGoat2MemorySnapshot(failing, "Device", status));
    expect(result.externalSources).toEqual({ state: "error", sources: [] });
    expect(result.files).toHaveLength(1);
    const success = await Effect.runPromise(loadGoat2MemorySnapshot(client(), "Device", status));
    expect(success.externalSources).toEqual({ state: "ready", sources: [] });
  });

  it("reads before removing the same revision and writes a create-only undo", async () => {
    const calls: unknown[] = [];
    const base = client();
    const instrumented = client({
      [GOAT2_MEMORY_METHODS.readFile]: (input) => { calls.push(["read", input]); return base[GOAT2_MEMORY_METHODS.readFile](input); },
      [GOAT2_MEMORY_METHODS.removeFile]: ((input: unknown) => { calls.push(["remove", input]); return Effect.succeed({}); }) as never,
      [GOAT2_MEMORY_METHODS.writeFile]: ((input: unknown) => { calls.push(["write", input]); return Effect.succeed({}); }) as never,
    });
    const cached = await removeGoat2MemoryWithUndo(instrumented, "USER.md");
    expect(cached).toEqual({ content: "Likes tea" });
    expect(await undoGoat2MemoryRemove(instrumented, "USER.md", cached.content)).toBe("restored");
    expect(calls).toEqual([
      ["read", { path: "USER.md" }],
      ["remove", { path: "USER.md", baseRevision: "r1" }],
      ["write", { path: "USER.md", content: "Likes tea", baseRevision: "" }],
    ]);
  });
  it("does not send remove if the read fails", async () => {
    const remove = vi.fn();
    const failing = client({
      [GOAT2_MEMORY_METHODS.readFile]: (() => Effect.fail(new Error("offline"))) as never,
      [GOAT2_MEMORY_METHODS.removeFile]: remove as never,
    });
    await expect(removeGoat2MemoryWithUndo(failing, "USER.md")).rejects.toThrow("offline");
    expect(remove).not.toHaveBeenCalled();
  });
  it("distinguishes revision conflicts from other undo failures", async () => {
    const write = vi.fn()
      .mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "memory_conflict" }))
      .mockReturnValueOnce(Effect.fail({ _tag: "Goat2CommandError", reason: "permission_denied", message: "Denied" }));
    const instrumented = client({ [GOAT2_MEMORY_METHODS.writeFile]: write as never });
    expect(await undoGoat2MemoryRemove(instrumented, "USER.md", "cached")).toBe("conflict");
    await expect(undoGoat2MemoryRemove(instrumented, "USER.md", "cached")).rejects.toThrow("Denied");
  });
  it("maps live wire data without fabricating configuration or enabling phone History writes", async () => {
    const base = client();
    const readInputs: unknown[] = [];
    const instrumented = client({
      [GOAT2_MEMORY_METHODS.readFile]: (input) => {
        readInputs.push(input);
        return base[GOAT2_MEMORY_METHODS.readFile](input);
      },
    });
    const snapshot = await Effect.runPromise(loadGoat2MemorySnapshot(instrumented, "Phone host", status));
    expect(readInputs).toEqual([]);
    expect(snapshot.deviceLabel).toBe("Phone host");
    expect(snapshot.deviceId).toBe("device-1");
    expect(snapshot.dreamEnabled).toBe(false);
    expect(snapshot.dreamRequireL1Approval).toBe(false);
    expect(snapshot.files[0]).toMatchObject({ path: "USER.md", currentFacts: [], historyVersionCount: 0, historyEntries: [], contentLoaded: false });
    const withHistory = withGoat2MemoryHistory(snapshot.files[0]!, {
      path: "USER.md", kind: "l1", content: "Likes tea", revision: "r1", bytes: 12,
      updatedAt: "2026-12-02T00:00:00Z", synced: true, virtualMerged: false,
      history: [{ revision: "r0", at: "2026-12-01T00:00:00Z", actor: "ui", content: "Likes coffee" }],
      conflicts: [],
    });
    expect(withHistory.historyVersionCount).toBe(1);
    expect(withHistory.historyEntries).toEqual(["Likes coffee"]);
    expect(withHistory.currentFacts).toEqual(["Likes tea"]);
    expect(withHistory.contentLoaded).toBe(true);
    expect(snapshot.historyRuns[0]).toMatchObject({ runId: "run-1", revertible: false });
    expect(snapshot.botConfigurationAvailable).toBe(false);
    expect(snapshot.effectivePromptSlots[0]).toMatchObject({ path: "USER.md", charsUsed: 9 });
    expect(snapshot.storage.quotaBytes).toBe(16 * 1024 * 1024);
  });

  it("streams real snapshots and propagates subscription failures", async () => {
    const first = await Effect.runPromise(watchGoat2MemorySnapshots(client(), "Phone host").pipe(Stream.take(1), Stream.runHead));
    expect(first._tag).toBe("Some");
    const failing = client({
      [GOAT2_MEMORY_METHODS.status]: () => Stream.fail(new Error("offline")) as unknown as Stream.Stream<MemoryStatusSnapshot, never>,
    });
    await expect(Effect.runPromise(watchGoat2MemorySnapshots(failing, "Phone host").pipe(Stream.runHead))).rejects.toThrow("offline");
  });

  it("does not read every file when status changes", async () => {
    const missing = client({
      [GOAT2_MEMORY_METHODS.readFile]: () => Effect.fail({ code: "not_found", reason: "memory_not_found", message: "removed" }) as never,
    });
    const snapshot = await Effect.runPromise(loadGoat2MemorySnapshot(missing, "Phone host", status));
    expect(snapshot.files.map((file) => file.path)).toEqual(["USER.md"]);
  });

  it("keeps the live route wired with retry and cleanup, without null stubs or maintenance commands", () => {
    const route = fs.readFileSync(path.resolve(__dirname, "./SettingsMemoryRouteScreen.tsx"), "utf8");
    const adapter = fs.readFileSync(path.resolve(__dirname, "./Goat2Memory.ts"), "utf8");
    expect(route).not.toContain("snapshot={null}");
    expect(route).not.toContain("actions={null}");
    expect(route).toContain("watchGoat2MemorySnapshots");
    expect(route).toContain("abort.abort()");
    expect(route).toContain("setRetryVersion");
    expect(route).toContain('gt("Try again")');
    for (const denied of ["syncNow", "compact", "rebuildIndex", "dreamNow", "cancelDream", "revertRun", "semanticAction"]) {
      expect(route).not.toContain(`GOAT2_MEMORY_METHODS.${denied}`);
      expect(adapter).not.toContain(`GOAT2_MEMORY_METHODS.${denied}`);
    }
  });
});
