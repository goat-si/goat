// @vitest-environment jsdom
import { act, Profiler } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import type { TimelineRow } from "./timelineRowContext";
import { TimelineThreadContext } from "../../timeline/threadContext.ts";
import { createTurnMemoryViewScheduler, timelineMemoryKey, TurnMemoryViewContext, UserMessageTurnMemory } from "./TurnMemoryDetails.tsx";
import { threadKey } from "../../host/threadIdentity.ts";
import { selectTimelineMemoryKeys } from "./turnMemoryVisibility.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const cleanups: Array<() => void> = [];
const originalVisibilityState = Object.getOwnPropertyDescriptor(document, "visibilityState");
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  if (originalVisibilityState) {
    Object.defineProperty(document, "visibilityState", originalVisibilityState);
  } else {
    delete (document as { visibilityState?: unknown }).visibilityState;
  }
  vi.useRealTimers();
});

function row(runId: string, memory = false) {
  return { kind: "message", id: `row-${runId}`, createdAt: "2026-12-01T00:00:00Z",
    durationStart: "2026-12-01T00:00:00Z", showAssistantMeta: false,
    showAssistantCopyButton: false, assistantCopyStreaming: false,
    message: { id: `msg-${runId}`, role: "user", text: "hello", createdAt: "2026-12-01T00:00:00Z", streaming: false, runId,
      ...(memory ? { turnMemory: { entries: [{ id: "local", kind: "recalled", excerpt: "Local memory" }] } } : {}) },
  } as unknown as Extract<TimelineRow, { kind: "message" }>;
}
function result(threadId: string, runId: string, excerpt = "Remote memory"): CommandResult {
  return { type: "command_result", reqId: "receipt", ok: true, value: { memoryTurnReceipt: {
    threadId, turnId: runId, updatedAt: "2026-12-01T00:00:00Z",
    entries: [{ id: "remote", kind: "recalled", excerpt, recordedAt: "2026-12-01T00:00:00Z" }],
  } } } as unknown as CommandResult;
}
function harness() {
  let snapshot = { connection: "open", fromCache: false, outbox: [], state: { threads: {}, cards: {}, bots: {} } } as unknown as HostSnapshot;
  const listeners = new Set<() => void>();
  const command = vi.fn<(body: CommandBody) => Promise<CommandResult>>().mockImplementation(async (body) =>
    result((body as { threadId: string }).threadId, (body as { turnId: string }).turnId));
  const client = { command, setDocumentHidden: () => {}, subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); }, getSnapshot: () => snapshot } as unknown as HostClient;
  const scheduler = createTurnMemoryViewScheduler(client);
  const container = document.createElement("div"); document.body.append(container);
  const root: Root = createRoot(container);
  function render(threadId: string, rows: ReturnType<typeof row>[]) {
    act(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <TimelineThreadContext.Provider value={threadId as never}>
        <TurnMemoryViewContext.Provider value={scheduler}>{rows.map((r) => <UserMessageTurnMemory key={r.id} row={r} />)}</TurnMemoryViewContext.Provider>
      </TimelineThreadContext.Provider>
    </HostProvider>));
  }
  function begin(threadId: string) { act(() => scheduler.beginView(threadId)); }
  function visible(threadId: string, runs: string[]) { act(() => scheduler.updateVisible(runs.map((turnId) => ({ threadId, turnId })))); }
  function update(patch: Partial<HostSnapshot>) { act(() => { snapshot = { ...snapshot, ...patch }; for (const listener of listeners) listener(); }); }
  cleanups.push(() => { act(() => { scheduler.endView(); root.unmount(); }); container.remove(); });
  return { command, container, render, begin, visible, update };
}
async function flush() { await act(async () => {}); }

describe("lazy turn memory receipts", () => {
  it("keeps the remote machine for a projected source even when a local thread has the same id", () => {
    const projected = { ...row("run"), showMemoryWork: true, projectedItem: { sourceThreadId: "same", sourceItemId: "item", item: { threadId: "same" } } } as unknown as TimelineRow;
    const machineKey = threadKey("same", { nodeId: "remote" });
    expect(timelineMemoryKey(projected, { } as HostClient, machineKey)).toEqual({ threadId: machineKey, turnId: "run" });
  });
  it("renders the matching receipt for a projected remote row", async () => {
    const h = harness();
    const machineKey = threadKey("same", { nodeId: "remote" });
    const projected = { ...row("run"), showMemoryWork: true, projectedItem: { sourceThreadId: "same", sourceItemId: "item", item: { threadId: "same" } } } as unknown as ReturnType<typeof row>;
    h.begin(machineKey); h.render(machineKey, [projected]); h.visible(machineKey, ["run"]);
    await flush();
    expect(h.command).toHaveBeenCalledWith(expect.objectContaining({ type: "memory_turn_receipt", threadId: machineKey, turnId: "run" }));
    expect(h.container.textContent).toContain("Recalled 1 memory");
    act(() => h.container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(h.container.textContent).toContain("Remote memory");
  });
  it("renders a receipt for a mounted visible turn without a memory tool log", async () => {
    const h = harness(); h.begin("visible"); h.render("visible", [row("run")]);
    await flush(); expect(h.command).not.toHaveBeenCalled();
    h.visible("visible", ["run"]); await flush();
    expect(h.command).toHaveBeenCalledWith(expect.objectContaining({ type: "memory_turn_receipt", threadId: "visible", turnId: "run" }));
    expect(h.container.textContent).toContain("Recalled 1 memory");
    act(() => h.container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(h.container.textContent).toContain("Remote memory");
  });

  it("reads only the eight visible turns out of thirty, newest first", async () => {
    const h = harness(); const rows = Array.from({ length: 30 }, (_, i) => row(String(i)));
    h.begin("bounded"); h.render("bounded", rows);
    const keys = selectTimelineMemoryKeys(rows, { start: 22, end: 29 }, { start: 22, end: 29 }, (r) => r.message.runId!);
    h.visible("bounded", keys); await flush();
    expect(h.command.mock.calls.map(([body]) => (body as { turnId: string }).turnId)).toEqual(["29", "28", "27", "26", "25", "24", "23", "22"]);
    h.render("bounded", rows); h.visible("bounded", keys); await flush();
    expect(h.command).toHaveBeenCalledTimes(8);
  });

  it("deduplicates duplicate visible turns and serializes requests", async () => {
    const h = harness(); const resolves: Array<(value: CommandResult) => void> = [];
    h.command.mockImplementation(() => new Promise((resolve) => resolves.push(resolve)));
    h.begin("serial"); h.render("serial", [row("one"), { ...row("one"), id: "duplicate" }, row("two")]);
    h.visible("serial", ["one", "one", "two"]); await flush();
    expect(h.command).toHaveBeenCalledTimes(1);
    await act(async () => resolves[0]!(result("serial", "one")));
    expect(h.command.mock.calls.map(([body]) => (body as { turnId: string }).turnId)).toEqual(["one", "two"]);
    await act(async () => resolves[1]!(result("serial", "two")));
    expect(h.container.querySelectorAll('[data-turn-memory="recalled"]')).toHaveLength(3);
  });

  it("pauses requests during a send and resumes after the debounce", async () => {
    vi.useFakeTimers();
    const h = harness(); h.begin("busy");
    h.update({ outbox: [{ target: { threadId: "busy" }, status: "sending" }] as never });
    h.render("busy", [row("run")]); h.visible("busy", ["run"]); await flush();
    expect(h.command).not.toHaveBeenCalled();
    h.update({ outbox: [] });
    await act(async () => { await vi.advanceTimersByTimeAsync(499); });
    expect(h.command).not.toHaveBeenCalled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(h.command).toHaveBeenCalledTimes(1);
  });

  it("does not apply an old response after switching views", async () => {
    const h = harness(); let resolve!: (value: CommandResult) => void;
    h.command.mockImplementation(() => new Promise((r) => { resolve = r; }));
    h.begin("old"); h.render("old", [row("same")]); h.visible("old", ["same"]); await flush();
    expect(h.command).toHaveBeenCalledTimes(1);
    h.begin("new"); h.render("new", [row("same")]);
    await act(async () => resolve(result("old", "same", "Old private memory")));
    expect(h.container.textContent).not.toContain("Old private memory");
    expect(h.container.querySelector('[data-turn-memory]')).toBeNull();
  });

  it("caches an empty receipt and keeps local memory available on expansion", async () => {
    const h = harness();
    h.command.mockResolvedValue({ type: "command_result", reqId: "receipt", ok: true, value: { memoryTurnReceipt: null } } as unknown as CommandResult);
    h.begin("empty"); h.render("empty", [row("run", true), row("other")]); h.visible("empty", ["run", "other"]); await flush();
    expect(h.command).toHaveBeenCalledTimes(2);
    expect(h.container.querySelectorAll('[data-turn-memory]')).toHaveLength(1);
    act(() => h.container.querySelector<HTMLElement>('[data-turn-memory] [role=button]')?.click());
    expect(h.container.textContent).toContain("Local memory");
    h.visible("empty", ["run", "other"]); await flush();
    expect(h.command).toHaveBeenCalledTimes(2);
  });

  it("recovers and renders the visible turn memory receipt on reconnect after an initial read failure", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.command
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r-fail",
        ok: false,
        error: { code: "unavailable", reason: "disconnected", message: "Disconnected", retryable: true },
      } as unknown as CommandResult)
      .mockResolvedValueOnce(result("recover", "run", "Recovered remote memory"));
    h.begin("recover");
    h.render("recover", [row("run")]);
    h.visible("recover", ["run"]);
    await flush();
    expect(h.command).toHaveBeenCalledTimes(1);
    expect(h.container.querySelector('[data-turn-memory="recalled"]')).toBeNull();

    h.update({ connection: "closed" as HostSnapshot["connection"] });
    h.update({ connection: "open" as HostSnapshot["connection"] });
    await flush();
    expect(h.command).toHaveBeenCalledTimes(2);
    expect(h.container.textContent).toContain("Recalled 1 memory");
    act(() => h.container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(h.container.textContent).toContain("Recovered remote memory");
  });

  it("retries a failed visible turn memory receipt only when the document becomes visible and cleans up on endView", async () => {
    vi.useFakeTimers();
    const h = harness();
    h.command
      .mockRejectedValueOnce(new Error("transient"))
      .mockResolvedValueOnce(result("vis", "run", "Visible retry memory"));
    h.begin("vis");
    h.render("vis", [row("run")]);
    h.visible("vis", ["run"]);
    await flush();
    expect(h.command).toHaveBeenCalledTimes(1);
    expect(h.container.querySelector('[data-turn-memory="recalled"]')).toBeNull();

    // Hidden visibilitychange must NOT trigger a retry.
    Object.defineProperty(document, "visibilityState", { configurable: true, value: "hidden" });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(h.command).toHaveBeenCalledTimes(1);

    Object.defineProperty(document, "visibilityState", { configurable: true, value: "visible" });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(h.command).toHaveBeenCalledTimes(2);
    expect(h.container.textContent).toContain("Recalled 1 memory");
    act(() => h.container.querySelector<HTMLElement>('[data-turn-memory="recalled"] [role=button]')?.click());
    expect(h.container.textContent).toContain("Visible retry memory");
  });

  it("does not re-render historical UserMessageTurnMemory rows when later turns append log lines", () => {
    const lineFor = (runId: string, id: string, toolName: string) => ({
      type: "item.completed",
      runId,
      item: {
        id,
        runId,
        type: "dynamic_tool",
        toolName,
        input: { query: "q", path: "/mem.md" },
      },
    });
    const initialLines = [lineFor("run-1", "mem-1", "memory_search")];
    let snapshot = {
      connection: "open",
      fromCache: false,
      outbox: [],
      state: { threads: { t1: { lines: initialLines } }, cards: {}, bots: {} },
    } as unknown as HostSnapshot;
    const listeners = new Set<() => void>();
    const client = {
      command: vi.fn(),
      setDocumentHidden: () => {},
      subscribe: (fn: () => void) => {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
      getSnapshot: () => snapshot,
    } as unknown as HostClient;

    let run1Renders = 0;
    let run2Renders = 0;
    const row1 = row("run-1");
    const row2 = row("run-2");
    const steerRow = {
      ...row("run-3"),
      message: { ...row("run-3").message, inputIntent: "steer" },
    } as unknown as ReturnType<typeof row>;
    const container = document.createElement("div");
    document.body.append(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <TimelineThreadContext.Provider value={"t1" as never}>
            <Profiler id="r1" onRender={() => { run1Renders += 1; }}>
              <UserMessageTurnMemory row={row1} />
            </Profiler>
            <Profiler id="r2" onRender={() => { run2Renders += 1; }}>
              <UserMessageTurnMemory row={row2} />
            </Profiler>
            <UserMessageTurnMemory row={steerRow} />
          </TimelineThreadContext.Provider>
        </HostProvider>,
      );
    });
    expect(run1Renders).toBe(1);
    expect(run2Renders).toBe(1);
    // Steer row must not register a client.subscribe listener.
    expect(listeners.size).toBe(2);

    // Append unrelated tool + memory tool lines to run-2: run-1 must NOT re-render!
    const nextLines = [
      ...initialLines,
      lineFor("run-2", "other-1", "read_file"),
      lineFor("run-2", "mem-2", "memory_search"),
    ];
    snapshot = {
      ...snapshot,
      state: { ...snapshot.state, threads: { t1: { lines: nextLines } } },
    } as unknown as HostSnapshot;
    act(() => {
      for (const listener of listeners) listener();
    });

    expect(run1Renders).toBe(1);
    expect(run2Renders).toBe(2);
  });
});
