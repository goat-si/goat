// Memory feed core (Part 3 slice 5A): the status subscription on an injected timer port, the command helpers on a
// structural frame source, and the wire parsers, with no DOM or Node timer globals.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, MemoryStatusSnapshot } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";
import type { TimerPort } from "./ports.ts";
import {
  DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS,
  MEMORY_DEFAULT_SEMANTIC_MODEL_ID,
  MemoryStatusFeedController,
  buildMemoryCommandBody,
  classifyMemoryCommandError,
  memoryReadFile,
  memoryExternalSources,
  memoryExternalSourceAdd,
  memoryExternalSourceRefresh,
  memoryExternalSourceRemove,
  memoryWriteFile,
  readMemoryStatusDetail,
  runMemoryCommand,
  watchMemoryStatus,
  type MemoryClientLike,
  type MemoryFrameSource,
  type MemoryStatusFeed,
  type MemoryStatusTransport,
} from "./memoryFeed.ts";

function fakeTimers() {
  const armed = new Map<number, { callback: () => void; ms: number }>();
  let next = 0;
  const port: TimerPort<number> = {
    setTimeout: (callback, ms) => { next += 1; armed.set(next, { callback, ms }); return next; },
    clearTimeout: (handle) => { armed.delete(handle); },
  };
  const fire = () => { for (const [id, t] of [...armed]) { armed.delete(id); t.callback(); } };
  return { port, armed, fire };
}

const snapshot = { enabled: true } as unknown as MemoryStatusSnapshot;
const ok = (value: unknown): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value }) as unknown as CommandResult;
const fail = (code: string, reason: string, details?: unknown): CommandResult =>
  ({ type: "command_result", reqId: "r", ok: false, error: { code, reason, message: "raw", retryable: false, ...(details ? { details } : {}) } }) as unknown as CommandResult;

describe("external memory sources", () => {
  it("sends each command and returns the host's source list", async () => {
    const sent: unknown[] = [];
    const value = { sources: [], supported: true };
    const client: MemoryClientLike = { command: async (body) => { sent.push(body); return ok({ memoryExternalSources: value }); } };
    expect(await memoryExternalSources(client)).toEqual({ ok: true, value });
    expect(await memoryExternalSourceAdd(client, { path: "/data/notes", label: "Notes" })).toEqual({ ok: true, value });
    expect(await memoryExternalSourceRefresh(client, { sourceId: "src-1" })).toEqual({ ok: true, value });
    expect(await memoryExternalSourceRemove(client, { sourceId: "src-1" })).toEqual({ ok: true, value });
    expect(sent).toEqual([
      { type: "memory_external_sources" },
      { type: "memory_external_source_add", path: "/data/notes", label: "Notes" },
      { type: "memory_external_source_refresh", sourceId: "src-1" },
      { type: "memory_external_source_remove", sourceId: "src-1" },
    ]);
  });

  it("preserves the host reason so the caller can localize failures", async () => {
    const client: MemoryClientLike = { command: async () => fail("invalid_argument", "external_source_not_absolute") };
    expect(await memoryExternalSourceAdd(client, { path: "Notes" })).toMatchObject({ ok: false, reason: "external_source_not_absolute" });
  });
});

describe("MemoryStatusFeedController", () => {
  it("arms its reply deadline on the injected timer port and reports unavailable when the host stays silent", () => {
    const sent: ClientFrame[] = [];
    const timers = fakeTimers();
    const feed = new MemoryStatusFeedController((f) => sent.push(f), () => "memory-1", timers.port);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    feed.watch((f) => seen.push(f));
    expect(sent).toEqual([{ type: "subscribe_memory", subId: "memory-1" }]);
    expect([...timers.armed.values()].map((t) => t.ms)).toEqual([DEFAULT_MEMORY_SUBSCRIBE_TIMEOUT_MS]);
    timers.fire();
    expect(seen.at(-1)).toMatchObject({ state: "unavailable", status: null });
  });

  it("asks again from an unavailable feed", () => {
    const sent: ClientFrame[] = [];
    let ids = 0;
    const feed = new MemoryStatusFeedController((f) => sent.push(f), () => "memory-" + ++ids, fakeTimers().port, 0);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    feed.watch((f) => seen.push(f));
    feed.onFrame({ type: "error", subId: "memory-1", code: "internal", message: "locked" } as unknown as HostFrame);
    seen.at(-1)!.retry!();
    expect(seen.at(-1)?.state).toBe("loading");
    expect(sent.at(-1)).toEqual({ type: "subscribe_memory", subId: "memory-2" });
    feed.onFrame({ type: "memory_status", subId: "memory-2", status: snapshot } as unknown as HostFrame);
    expect(seen.at(-1)).toEqual({ state: "ready", status: snapshot, message: null });
  });

  it("clears the deadline when memory_status arrives and keeps the last status while disconnected", () => {
    const timers = fakeTimers();
    const sent: ClientFrame[] = [];
    const feed = new MemoryStatusFeedController((f) => sent.push(f), () => "memory-1", timers.port, 50);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    const stop = feed.watch((f) => seen.push(f));
    expect(feed.onFrame({ type: "memory_status", subId: "memory-1", status: snapshot } as unknown as HostFrame)).toBe(true);
    expect(timers.armed.size).toBe(0);
    feed.onClosed();
    expect(seen.at(-1)).toEqual({ state: "disconnected", status: snapshot, message: "Disconnected from host." });
    feed.onOpen();
    stop();
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: "memory-1" });
  });

  it("treats an unscoped bad_frame naming subscribe_memory as unavailable", () => {
    const feed = new MemoryStatusFeedController(() => {}, () => "memory-1", fakeTimers().port, 0);
    const seen: MemoryStatusFeed[] = [];
    feed.onOpen();
    feed.watch((f) => seen.push(f));
    feed.onFrame({ type: "error", code: "bad_frame", message: "unknown variant subscribe_memory" } as unknown as HostFrame);
    expect(seen.at(-1)?.state).toBe("unavailable");
  });
});

describe("watchMemoryStatus", () => {
  it("wires a structural transport and unhooks it on stop", () => {
    const sent: ClientFrame[] = [];
    const frameCbs = new Set<(f: HostFrame) => void>();
    const stateCbs = new Set<(s: "connecting" | "open" | "closed") => void>();
    const transport: MemoryStatusTransport = {
      state: "open",
      send: (f) => sent.push(f),
      onFrame: (cb) => { frameCbs.add(cb); return () => frameCbs.delete(cb); },
      onState: (cb) => { stateCbs.add(cb); return () => stateCbs.delete(cb); },
    };
    const seen: MemoryStatusFeed[] = [];
    const stop = watchMemoryStatus(transport, (f) => seen.push(f), fakeTimers().port);
    const subId = (sent[0] as { subId: string }).subId;
    for (const cb of frameCbs) cb({ type: "memory_status", subId, status: snapshot } as unknown as HostFrame);
    expect(seen.at(-1)).toEqual({ state: "ready", status: snapshot, message: null });
    stop();
    expect(frameCbs.size).toBe(0);
    expect(stateCbs.size).toBe(0);
  });

  it("reports unavailable without a transport", () => {
    const seen: MemoryStatusFeed[] = [];
    watchMemoryStatus(null, (f) => seen.push(f), fakeTimers().port);
    expect(seen).toEqual([{ state: "unavailable", status: null, message: "Memory is not available on this host yet." }]);
  });
});

describe("memory commands", () => {
  it("drops undefined fields when building a body", () => {
    expect(buildMemoryCommandBody("memory_read_file", { path: "USER.md", includeHistory: undefined })).toEqual({ type: "memory_read_file", path: "USER.md" });
  });

  it("settles unavailable when the frame source sees an unscoped bad_frame for the command", async () => {
    const frameCbs = new Set<(f: HostFrame) => void>();
    const source: MemoryFrameSource = { onFrame: (cb) => { frameCbs.add(cb); return () => frameCbs.delete(cb); } };
    const client: MemoryClientLike = { command: () => new Promise<CommandResult>(() => {}) };
    const pending = runMemoryCommand(client, buildMemoryCommandBody("memory_compact"), source);
    for (const cb of frameCbs) cb({ type: "error", code: "bad_frame", message: "unknown variant memory_compact" } as unknown as HostFrame);
    await expect(pending).resolves.toMatchObject({ ok: false, kind: "unavailable" });
    expect(frameCbs.size).toBe(0);
  });

  it("returns the write conflict as a value and classifies refusals", async () => {
    const client: MemoryClientLike = {
      command: async () => fail("conflict", "memory_conflict", { currentRevision: "r2", currentContent: "new" }),
    };
    await expect(memoryWriteFile(client, { path: "USER.md", content: "x" })).resolves.toEqual({
      ok: true, value: { status: "conflict", currentRevision: "r2", currentContent: "new" },
    });
    expect(classifyMemoryCommandError(fail("refused", "memory_store_full")).kind).toBe("budget_full");
    expect(classifyMemoryCommandError(fail("x", "unknown_command")).kind).toBe("unavailable");
  });

  it("extracts the read result and flags an invalid answer", async () => {
    const doc = { path: "USER.md", content: "hi" };
    await expect(memoryReadFile({ command: async () => ok({ memoryFile: doc }) }, { path: "USER.md" })).resolves.toEqual({ ok: true, value: doc });
    await expect(memoryReadFile({ command: async () => ok({}) }, { path: "USER.md" })).resolves.toEqual({
      ok: false, kind: "failed", message: "Invalid memory file response.",
    });
  });
});

describe("readMemoryStatusDetail", () => {
  it("defaults the v2 fields for an older host and reads snake_case from a newer one", () => {
    expect(readMemoryStatusDetail(snapshot)).toMatchObject({ hasV2Fields: false, episodicRetention: "90d", semantic: { modelId: MEMORY_DEFAULT_SEMANTIC_MODEL_ID, state: "not_downloaded" } });
    const v2 = { dream_enabled: true, semantic: { state: "ready_warm", download_percent: 99.6 } } as unknown as MemoryStatusSnapshot;
    expect(readMemoryStatusDetail(v2)).toMatchObject({ hasV2Fields: true, dreamEnabled: true, semantic: { state: "ready_warm", downloadPercent: 100 } });
  });

  it("reads how many vectors a build kept, and leaves the field out for an older host", () => {
    const build = { reason: "changed_files", provider: "CPU", outcome: "committed", items: 1, chunks: 3 };
    const read = (vectorBuild: object) =>
      readMemoryStatusDetail({ semantic: { state: "ready_warm", vectorBuild } } as unknown as MemoryStatusSnapshot).semantic.vectorBuild;
    expect(read({ ...build, reusedChunks: 1271 })).toEqual({ ...build, reusedChunks: 1271 });
    expect(read(build)).toEqual(build);
  });
});
