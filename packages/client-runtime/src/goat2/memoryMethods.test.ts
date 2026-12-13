import { Effect, Stream } from "effect";
import { describe, expect, it } from "vite-plus/test";
import type { MemoryStatusSnapshot } from "@goat2/contracts-rs";
import { GOAT2_MEMORY_METHODS, decodeGoat2MemoryStatus } from "@goat2/client/memory";
import { GOAT2_MEMORY_SETTINGS_METHODS } from "./memoryMethods.ts";
import {
  forgetGoat2Memory,
  getGoat2MemoryEffectivePrompt, listGoat2MemoryExternalSources, listGoat2MemoryFiles, listGoat2MemoryHistoryRuns,
  readGoat2MemoryFile, removeGoat2MemoryFile, searchGoat2Memory, subscribeGoat2Memory, writeGoat2MemoryFile,
} from "./memoryMethods.ts";
import { goat2Methods } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

describe("phone Memory wire", () => {
  it("sends only the supported commands and returns their payloads", async () => {
    const payloads = {
      memory_external_sources: { memoryExternalSources: { sources: [] } },
      memory_list_files: { memoryFiles: [{ path: "USER.md" }] },
      memory_read_file: { memoryFile: { path: "USER.md", content: "hello" } },
      memory_write_file: { memoryEdit: { path: "USER.md", revision: "r1" } },
      memory_search: { memorySearch: { query: "hello", hits: [] } },
      memory_list_history_runs: { memoryHistoryRuns: [{ runId: "r1" }] },
      memory_effective_prompt: { memoryEffectivePrompt: { rendered: "hello", slots: [] } },
      memory_remove_file: { memoryRemove: { path: "USER.md", runId: "r2", removed: true } },
      memory_forget: { memoryForget: { tombstoneId: "t1", noop: false } },
    };
    const host = makeHostDouble({ command: (frame) => ({
      type: "command_result", ok: true,
      value: payloads[frame.type as keyof typeof payloads] as never,
    }) });
    const results = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* Effect.all([
        listGoat2MemoryExternalSources(wire),
        listGoat2MemoryFiles(wire, { prefix: "bots/", includeConflicts: false }),
        readGoat2MemoryFile(wire, { path: "USER.md", includeHistory: true }),
        writeGoat2MemoryFile(wire, { path: "USER.md", content: "hello", baseRevision: "" }),
        searchGoat2Memory(wire, { query: "hello", scope: "project", projectKey: "p", threadId: "t", limit: 3 }),
        listGoat2MemoryHistoryRuns(wire, { limit: 5, kind: "edit" }),
        getGoat2MemoryEffectivePrompt(wire, { botId: "bot" }),
        removeGoat2MemoryFile(wire, { path: "USER.md", baseRevision: "rev" }),
        forgetGoat2Memory(wire, { path: "USER.md" }),
      ]);
    })));
    expect(results).toEqual(Object.values(payloads).map((value) => Object.values(value)[0]));
    expect(host.sent.map((frame) => {
      if (!("clientRequestId" in frame)) throw new Error("expected command");
      const { reqId: _reqId, clientRequestId: _clientRequestId, ...rest } = frame;
      return rest;
    })).toEqual([
      { type: "memory_external_sources" },
      { type: "memory_list_files", prefix: "bots/", includeConflicts: false },
      { type: "memory_read_file", path: "USER.md", includeHistory: true },
      { type: "memory_write_file", path: "USER.md", content: "hello", baseRevision: "" },
      { type: "memory_search", query: "hello", scope: "project", projectKey: "p", threadId: "t", limit: 3 },
      { type: "memory_list_history_runs", limit: 5, kind: "edit" },
      { type: "memory_effective_prompt", botId: "bot" },
      { type: "memory_remove_file", path: "USER.md", baseRevision: "rev" },
      { type: "memory_forget", path: "USER.md" },
    ]);
  });

  it.each([undefined, false, true])("decodes skipped booleans with wire value %s", (value) => {
    const fields = value === undefined ? {} : { dreamEnabled: value, dreamRequireL1Approval: value, hasGitDir: value };
    const status = decodeGoat2MemoryStatus(fields as MemoryStatusSnapshot);
    expect([status.dreamEnabled, status.dreamRequireL1Approval, status.hasGitDir]).toEqual(Array(3).fill(value ?? false));
    expect(status.semantic?.enabled).toBe(false);
    expect(status.episodicRetention).toBe("90d");
  });

  it("subscribes, decodes status, and unsubscribes", async () => {
    const host = makeHostDouble({ onSend(frame, { push }) {
      if (frame.type === "subscribe_memory") push({ type: "memory_status", subId: frame.subId, status: { enabled: true, syncEnabled: false } });
    } });
    const status = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* subscribeGoat2Memory(wire).pipe(Stream.take(1), Stream.runCollect);
    })));
    expect(Array.from(status)[0]).toMatchObject({ enabled: true, syncEnabled: false, dreamEnabled: false, hasGitDir: false });
    const subscription = host.sent.find((f) => f.type === "subscribe_memory");
    expect(subscription).toBeDefined();
    expect(host.sent).toContainEqual({ type: "unsubscribe", subId: subscription?.subId });
  });

  it("propagates host errors and rejects a missing result", async () => {
    const host = makeHostDouble({ command: (frame) => frame.type === "memory_read_file"
      ? { type: "command_result", ok: false, error: { code: "permission_denied", reason: "forbidden", message: "Denied", retryable: false } }
      : { type: "command_result", ok: true, value: {} } });
    const errors = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* Effect.all([Effect.flip(readGoat2MemoryFile(wire, { path: "x" })), Effect.flip(listGoat2MemoryFiles(wire))]);
    })));
    expect(errors[0]).toMatchObject({ code: "permission_denied", reason: "forbidden", message: "Denied" });
    expect(errors[1]).toMatchObject({ message: "Host did not return memoryFiles" });
  });

  it("propagates subscription errors and rejects a malformed list", async () => {
    const host = makeHostDouble({
      onSend(frame, { push }) {
        if (frame.type === "subscribe_memory") push({ type: "error", subId: frame.subId, code: "unavailable", message: "Unavailable" });
      },
      command: () => ({ type: "command_result", ok: true, value: { memoryFiles: {} } as never }),
    });
    const errors = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* Effect.all([
        Effect.flip(subscribeGoat2Memory(wire).pipe(Stream.runCollect)),
        Effect.flip(listGoat2MemoryFiles(wire)),
      ]);
    })));
    expect(errors[0]).toMatchObject({ code: "unavailable", message: "Unavailable" });
    expect(errors[1]).toMatchObject({ message: "Host did not return memoryFiles" });
  });

  it("registers the exact phone surface and no maintenance methods", () => {
    expect(Object.keys(goat2Methods).filter((name) => name.startsWith("goat2.memory."))).toEqual([
      "goat2.memory.externalSources", ...Object.values(GOAT2_MEMORY_METHODS),
      // #5921: the person's memory and Dreaming settings and provider consent (phone policy: settings:write).
      ...Object.values(GOAT2_MEMORY_SETTINGS_METHODS),
    ]);
    for (const denied of [
      "goat2.memory.externalSourceAdd", "goat2.memory.externalSourceRefresh", "goat2.memory.externalSourceRemove",
      "goat2.memory.syncNow", "goat2.memory.compact", "goat2.memory.rebuildIndex",
      "goat2.memory.dreamNow", "goat2.memory.cancelDream", "goat2.memory.revertRun", "goat2.memory.semanticAction",
    ]) expect(goat2Methods[denied]).toBeUndefined();
  });
});
