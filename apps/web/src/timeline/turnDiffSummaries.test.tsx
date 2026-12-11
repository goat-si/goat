// @vitest-environment jsdom
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, RunId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { blankCard, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Lines } from "./projectThread.ts";
import { deriveTurnDiffSummaries, toTimelineTurnDiffSummaries } from "./turnDiffSummaries.ts";
import { deriveRevertTurnCountByUserMessageId } from "../sessionRevert.ts";
import { deriveTimelineEntriesFromVisibleTurnItems } from "../session-logic.ts";
import { ChangedFilesCard } from "../components/chat/ChangedFilesTree.tsx";
import { buildTurnDiffTree } from "../components/chat/turnDiffTree.ts";
import { turnDiffFromHost, useTurnDiffFromHost } from "./turnDiffFromHost.ts";
import {
  FileChangeInlineDiff,
  InlineDiffErrorBoundary,
  PlainUnifiedPatch,
} from "../components/chat/FileChangeInlineDiff.tsx";
import { HostProvider } from "../host/HostProvider.tsx";
import { useCheckpointRollbackStore } from "../state/checkpointRollback.ts";
import type { HostClient } from "../host/client.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("turnDiffSummaries & ChangedFilesCard", () => {
  it("reloads a settled turn diff when the effective cwd changes", async () => {
    let card = blankCard("t", "user", "test", "2026-01-01T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/repo" });
    const listeners = new Set<() => void>();
    const vcsDiff = vi.fn(async () => ({ state: "ready", scope: "turn", runId: "r", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] }));
    let hasCards = false;
    const client = { vcsDiff, setDocumentHidden: () => {}, getSnapshot: () => hasCards ? ({ connection: "open", state: { cards: { t: card } } }) : ({ connection: "open" }), subscribe: (fn: () => void) => { listeners.add(fn); return () => listeners.delete(fn); } } as unknown as HostClient;
    const summary = { runId: "r", files: [], filesTotal: { count: 0, additions: 0, deletions: 0 } } as unknown as Parameters<typeof useTurnDiffFromHost>[0];
    function Probe() { useTurnDiffFromHost(summary, "t"); return null; }
    render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Probe /></HostProvider>);
    await act(async () => { await Promise.resolve(); });
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    await act(async () => {
      hasCards = true;
      card = { ...card, effectiveCwd: "/worktree" };
      for (const listener of listeners) listener();
      await Promise.resolve();
    });
    expect(vcsDiff).toHaveBeenCalledTimes(2);
  });
  it("waits for run.finished even after an interim assistant message, including replay", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t, { type: "run.started", runId: "r-live", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r-live", engineLocator: null, item: makeItem("t-1", "r-live", "edit", t, { type: "file_change", fileName: "README.md", additions: 1, deletions: 0 }) }),
      makeLine(3, t, { type: "item.completed", runId: "r-live", engineLocator: null, item: makeItem("t-1", "r-live", "msg", t, { type: "assistant_message", messageId: "msg", text: "Delegating", streaming: false }) }),
    ];
    const running = projectGoat2Lines("t-1", lines);
    expect(deriveTurnDiffSummaries(running.visibleTurnItems, running.runs)).toEqual([]);
    expect(deriveTurnDiffSummaries(running.visibleTurnItems, [])).toEqual([]);
    const finished = projectGoat2Lines("t-1", [...lines, makeLine(4, t, { type: "run.finished", runId: "r-live", outcome: "completed" })]);
    expect(deriveTurnDiffSummaries(finished.visibleTurnItems, finished.runs)).toHaveLength(1);
    const replay = projectGoat2Lines("t-1", [...lines.slice(1), makeLine(4, t, { type: "run.finished", runId: "r-live", outcome: "completed" })]);
    expect(deriveTurnDiffSummaries(replay.visibleTurnItems, replay.runs)).toHaveLength(1);
  });

  it("attaches interrupted runs to the last commentary, even after a final answer", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "final", t, { type: "assistant_message", messageId: "final", text: "Done", phase: "final_answer", streaming: false }) }),
      makeLine(3, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "later", t, { type: "assistant_message", messageId: "later", text: "Working", phase: "commentary", streaming: false }) }),
    ];
    const running = projectGoat2Lines("t", lines);
    expect(deriveTurnDiffSummaries(running.visibleTurnItems, running.runs)).toEqual([]);
    const interrupted = projectGoat2Lines("t", [...lines, makeLine(4, t, { type: "run.finished", runId: "r", outcome: "interrupted" })]);
    expect(deriveTurnDiffSummaries(interrupted.visibleTurnItems, interrupted.runs)[0]?.assistantMessageId).toBe("later");
    const onlyCommentary = projectGoat2Lines("t", [lines[0]!, lines[2]!, makeLine(4, t, { type: "run.finished", runId: "r", outcome: "completed" })]);
    expect(deriveTurnDiffSummaries(onlyCommentary.visibleTurnItems, onlyCommentary.runs)[0]?.assistantMessageId).toBeNull();
    const done = projectGoat2Lines("t", [...lines, makeLine(4, t, { type: "run.finished", runId: "r", outcome: "completed" })]);
    expect(deriveTurnDiffSummaries(done.visibleTurnItems, done.runs)[0]?.assistantMessageId).toBe("final");
  });

  it("attaches failed and host-lost runs to their last assistant message, as v1 does for every run end", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "note", t, { type: "assistant_message", messageId: "note", text: "Editing", phase: "commentary", streaming: false }) }),
    ];
    for (const outcome of ["failed", "unknown"] as const) {
      const ended = projectGoat2Lines("t", [...lines, makeLine(3, t, { type: "run.finished", runId: "r", outcome })]);
      expect(deriveTurnDiffSummaries(ended.visibleTurnItems, ended.runs)[0]?.assistantMessageId).toBe("note");
    }
  });

  it("reads a host turn whose capture is reserved or was cancelled as not ready", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const ended = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "run.finished", runId: "r", outcome: "interrupted" }),
    ]);
    const statusFor = (status: string) =>
      deriveTurnDiffSummaries(ended.visibleTurnItems, ended.runs, undefined, [{ turn: 1, runId: "r", status, capturedAt: t }] as never)[0]?.status;
    expect(statusFor("ready")).toBe("ready");
    expect(statusFor("running")).toBe("stale");
    expect(statusFor("pending")).toBe("stale");
    expect(statusFor("cancelled")).toBe("missing");
  });
  it("keeps a stopped run's checkpoint when its edit was cut off by the stop", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "comment", t, { type: "assistant_message", messageId: "comment", text: "Editing", phase: "commentary", streaming: false }) }),
      makeLine(3, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "edit", t, { type: "file_change", fileName: "a.txt", status: "interrupted" }) }),
      makeLine(4, t, { type: "run.finished", runId: "r", outcome: "interrupted" }),
    ];
    const stopped = projectGoat2Lines("t", lines);
    const hostTurns = [
      { turn: 0, runId: null, status: "ready", capturedAt: t },
      { turn: 1, runId: "r", status: "ready", capturedAt: t, files: { count: 2, additions: 3, deletions: 1 } },
    ] as never;
    const [summary] = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(stopped.visibleTurnItems, stopped.runs, undefined, hostTurns));
    expect(summary).toMatchObject({ runId: "r", checkpointTurnCount: 1, status: "ready", assistantMessageId: "comment", filesTotal: { count: 2, additions: 3, deletions: 1 } });
    // The host's turn list for the run fills in the files the cut-off item did not report.
    const resolved = turnDiffFromHost(summary!, {
      state: "ready", scope: "turn", runId: "r", turn: 1,
      files: [{ path: "a.txt", changeType: "modified", additions: 2, deletions: 1 }, { path: "b.txt", changeType: "added", additions: 1, deletions: 0 }],
      totals: { count: 2, additions: 3, deletions: 1 }, turns: [],
    } as never);
    expect(resolved.files.map((file) => file.path)).toEqual(["a.txt", "b.txt"]);
  });


  it("shares in-flight host reads and restores settled results synchronously on remount", async () => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "cache-run", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "cache-run", engineLocator: null, item: makeItem("t", "cache-run", "msg", t, { type: "assistant_message", messageId: "msg", text: "Done", streaming: false }) }),
      makeLine(3, t, { type: "run.finished", runId: "cache-run", outcome: "completed" }),
    ]);
    const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
    const list = { scope: "turn" as const, state: "ready" as const, runId: "cache-run", files: [{ path: "cached.txt", previousPath: null, additions: 1, deletions: 0 }], totals: { count: 1, additions: 1, deletions: 0 }, turns: [] };
    let resolve!: (value: typeof list) => void;
    const vcsDiff = vi.fn(() => new Promise<typeof list>((done) => { resolve = done; }));
    const client = { vcsDiff, getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {}, setDocumentHidden: () => {} } as unknown as HostClient;
    const value = { client, now: () => new Date(), desktop: false, build: null };
    function Reader() { return <span>{useTurnDiffFromHost(summary, "cache-thread").files[0]?.path ?? "pending"}</span>; }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    act(() => root.render(<HostProvider value={value}><Reader /><Reader /></HostProvider>));
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    await act(async () => { resolve(list); });
    act(() => root.render(<HostProvider value={value} children={undefined} />));
    act(() => root.render(<HostProvider value={value}><Reader /></HostProvider>));
    expect(container.textContent).toBe("cached.txt");
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    act(() => useCheckpointRollbackStore.setState({ diffEpochByThread: { "cache-thread": 1 } }));
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    expect(container.textContent).toBe("cached.txt");
    await act(async () => { resolve(list); });
    act(() => useCheckpointRollbackStore.getState().resetForTests());
  });

  it.each(["unavailable", "not_repository"] as const)("retries %s on remount and caches ready", async (state) => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "retry-remount", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "retry-remount", engineLocator: null, item: makeItem("t", "retry-remount", "edit", t, { type: "file_change", fileName: "projected.txt", additions: 1, deletions: 0 }) }),
      makeLine(3, t, { type: "run.finished", runId: "retry-remount", outcome: "completed" }),
    ]);
    const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
    const base = { scope: "turn" as const, runId: "retry-remount", files: [{ path: "ready.txt", previousPath: null, additions: 1, deletions: 0 }], totals: { count: 1, additions: 1, deletions: 0 }, turns: [] };
    let resolve!: (value: typeof base & { state: "ready" }) => void;
    const vcsDiff = vi.fn().mockResolvedValueOnce({ ...base, state }).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    const client = { vcsDiff, getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {}, setDocumentHidden: () => {} } as unknown as HostClient;
    const value = { client, now: () => new Date(), desktop: false, build: null };
    function Reader() { return <span>{useTurnDiffFromHost(summary, "retry-remount-thread").files[0]?.path}</span>; }
    const container = document.createElement("div");
    const root = createRoot(container);
    cleanup = () => act(() => root.unmount());
    await act(async () => { root.render(<HostProvider value={value}><Reader /></HostProvider>); });
    act(() => root.render(<HostProvider value={value} children={undefined} />));
    act(() => root.render(<HostProvider value={value}><Reader /></HostProvider>));
    expect(container.textContent).toBe("projected.txt");
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    await act(async () => { resolve({ ...base, state: "ready" }); });
    expect(container.textContent).toBe("ready.txt");
    act(() => root.render(<HostProvider value={value} children={undefined} />));
    act(() => root.render(<HostProvider value={value}><Reader /></HostProvider>));
    expect(container.textContent).toBe("ready.txt");
    expect(vcsDiff).toHaveBeenCalledTimes(2);
  });

  it("retries pending checkpoints and caches the ready response", async () => {
    vi.useFakeTimers();
    try {
      const t = "2026-11-30T00:00:00.000Z";
      const projected = projectGoat2Lines("t", [
        makeLine(1, t, { type: "run.started", runId: "pending-run", inputIds: [], generation: 1, engineRef: null }),
        makeLine(2, t, { type: "item.completed", runId: "pending-run", engineLocator: null, item: makeItem("t", "pending-run", "msg", t, { type: "assistant_message", messageId: "msg", text: "Done", streaming: false }) }),
        makeLine(3, t, { type: "run.finished", runId: "pending-run", outcome: "completed" }),
      ]);
      const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
      const base = { scope: "turn" as const, runId: "pending-run", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] };
      const vcsDiff = vi.fn().mockResolvedValueOnce({ ...base, state: "waiting_for_checkpoint" }).mockResolvedValue({ ...base, state: "ready" });
      const client = { vcsDiff, getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {}, setDocumentHidden: () => {} } as unknown as HostClient;
      const value = { client, now: () => new Date(), desktop: false, build: null };
      function Reader() { useTurnDiffFromHost(summary, "pending-thread"); return null; }
      const host = document.createElement("div");
      const root = createRoot(host);
      cleanup = () => act(() => root.unmount());
      await act(async () => { root.render(<HostProvider value={value}><Reader /></HostProvider>); });
      expect(vcsDiff).toHaveBeenCalledTimes(1);
      await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
      expect(vcsDiff).toHaveBeenCalledTimes(2);
      act(() => root.render(<HostProvider value={value} children={undefined} />));
      act(() => root.render(<HostProvider value={value}><Reader /></HostProvider>));
      expect(vcsDiff).toHaveBeenCalledTimes(2);
    } finally { vi.useRealTimers(); }
  });

  it("expires non-ready results when reconnecting while the card is unmounted", async () => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "reconnect-run", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "reconnect-run", engineLocator: null, item: makeItem("t", "reconnect-run", "msg", t, { type: "assistant_message", messageId: "msg", text: "Done", streaming: false }) }),
      makeLine(3, t, { type: "run.finished", runId: "reconnect-run", outcome: "completed" }),
    ]);
    const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
    const base = { scope: "turn" as const, runId: "reconnect-run", files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] };
    const vcsDiff = vi.fn().mockResolvedValueOnce({ ...base, state: "unavailable" }).mockResolvedValue({ ...base, state: "ready" });
    let connection = "open";
    const listeners = new Set<() => void>();
    const client = { vcsDiff, getSnapshot: () => ({ connection }), subscribe: (listener: () => void) => { listeners.add(listener); return () => listeners.delete(listener); }, setDocumentHidden: () => {} } as unknown as HostClient;
    const value = { client, now: () => new Date(), desktop: false, build: null };
    function Reader() { useTurnDiffFromHost(summary, "reconnect-thread"); return null; }
    const root = createRoot(document.createElement("div"));
    cleanup = () => act(() => root.unmount());
    await act(async () => { root.render(<HostProvider value={value}><Reader /></HostProvider>); });
    expect(vcsDiff).toHaveBeenCalledTimes(1);
    act(() => root.render(<HostProvider value={value} children={undefined} />));
    act(() => { connection = "closed"; listeners.forEach((listener) => listener()); connection = "open"; listeners.forEach((listener) => listener()); });
    await act(async () => { root.render(<HostProvider value={value}><Reader /></HostProvider>); });
    expect(vcsDiff).toHaveBeenCalledTimes(2);
    act(() => root.render(<HostProvider value={value} children={undefined} />));
    act(() => { connection = "closed"; listeners.forEach((listener) => listener()); connection = "open"; listeners.forEach((listener) => listener()); });
    await act(async () => { root.render(<HostProvider value={value}><Reader /></HostProvider>); });
    expect(vcsDiff).toHaveBeenCalledTimes(2);
  });

  it("retries a failed in-flight request after reconnect", async () => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "retry-run", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "retry-run", engineLocator: null, item: makeItem("t", "retry-run", "msg", t, { type: "assistant_message", messageId: "msg", text: "Done", streaming: false }) }),
      makeLine(3, t, { type: "run.finished", runId: "retry-run", outcome: "completed" }),
    ]);
    const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
    const ready = { scope: "turn" as const, runId: "retry-run", state: "ready" as const, files: [], totals: { count: 0, additions: 0, deletions: 0 }, turns: [] };
    let reject!: (error: Error) => void;
    const vcsDiff = vi.fn().mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; })).mockResolvedValue(ready);
    let connection = "open";
    const listeners = new Set<() => void>();
    const client = { vcsDiff, getSnapshot: () => ({ connection }), subscribe: (listener: () => void) => { listeners.add(listener); return () => listeners.delete(listener); }, setDocumentHidden: () => {} } as unknown as HostClient;
    const value = { client, now: () => new Date(), desktop: false, build: null };
    function Reader() { useTurnDiffFromHost(summary, "retry-thread"); return null; }
    const root = createRoot(document.createElement("div"));
    cleanup = () => act(() => root.unmount());
    act(() => root.render(<HostProvider value={value}><Reader /></HostProvider>));
    act(() => { connection = "closed"; listeners.forEach((listener) => listener()); connection = "open"; listeners.forEach((listener) => listener()); });
    await act(async () => { reject(new Error("disconnected")); });
    expect(vcsDiff).toHaveBeenCalledTimes(2);
  });

  it("uses replay checkpoints to distinguish a settled run from the active run", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const card = blankCard("t-1", "user", "test", t, { botId: null, parent: null, model: "m", cwd: "/repo" });
    const fold = { activeRunId: "r-live", activeRunInputIds: [], activeRunReachedEngine: true, heldInputs: [], openRequests: [], runningChildIds: [], lastRunOutcome: "completed" as const, counters: { inputs: 1, runs: 1, items: 1 }, queuedInputs: [] };
    const events: LogLine[] = [makeLine(1, t, { type: "checkpoint", card, fold })];
    for (const [index, runId] of ["r-old", "r-live"].entries()) {
      events.push(makeLine(index * 2 + 2, t, { type: "item.completed", runId, engineLocator: null, item: makeItem("t-1", runId, `edit-${runId}`, t, { type: "file_change", fileName: `${runId}.txt`, additions: 1, deletions: 0 }) }));
      events.push(makeLine(index * 2 + 3, t, { type: "item.completed", runId, engineLocator: null, item: makeItem("t-1", runId, `msg-${runId}`, t, { type: "assistant_message", messageId: `msg-${runId}`, text: "Update", streaming: false }) }));
    }
    events.push(makeLine(6, t, { type: "input.accepted", inputId: "next-user", from: { kind: "user" }, mode: "followup", text: "Next", clientRequestId: "next-user" } as unknown as Parameters<typeof makeLine>[2]));
    events.push(makeLine(7, t, { type: "input.delivered", inputId: "next-user", runId: "r-live", as: "followup", outcome: "accepted" }));
    const projected = projectGoat2Lines("t-1", events);
    expect(projected.runs.at(-1)?.runId).toBe("r-live");
    const hostTurns = [{ turn: 7, runId: "r-old", status: "ready" as const, commit: "abc", capturedAt: t }];
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", hostTurns);
    expect(summaries.map((summary) => [summary.runId, summary.checkpointTurnCount])).toEqual([["r-old", 7]]);
    const entries = deriveTimelineEntriesFromVisibleTurnItems({ visibleTurnItems: projected.visibleTurnItems, optimisticMessages: [] });
    const mapping = deriveRevertTurnCountByUserMessageId({ timelineEntries: entries, checkpoints: toTimelineTurnDiffSummaries(summaries), threadStartCheckpointAvailable: true });
    expect(mapping.get("req:next-user" as never)).toBe(7);
  });
  it("derives TurnDiffSummary entries per run from completed file_change items", () => {
    const t0 = "2026-11-30T00:00:00.000Z";
    const t1 = "2026-11-30T00:00:05.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "fc-1", t0, {
          type: "file_change",
          fileName: "/repo/src/app.ts",
          additions: 12,
          deletions: 3,
        }),
      }),
      makeLine(3, t1, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "msg-1", t1, {
          type: "assistant_message",
          messageId: "msg-1",
          text: "Updated app.ts",
          streaming: false,
        }),
      }),
      makeLine(4, t1, { type: "run.finished", runId: "r-1", outcome: "completed" }),
    ];

    const projected = projectGoat2Lines("t-1", lines);
    expect(projected.undecodable).toEqual([]);
    const summaries = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo");
    expect(summaries).toHaveLength(1);
    expect(summaries[0]!.runId).toBe("r-1");
    expect(summaries[0]!.assistantMessageId).toBe("msg-1");
    expect(summaries[0]!.files).toEqual([
      { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3 },
    ]);
    expect(summaries[0]!.filesTotal).toEqual({ count: 1, additions: 12, deletions: 3 });
  });

  it("keeps unknown, repeated, multi-file and renamed edit statistics honest", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const done = (seq: number, body: Record<string, unknown> & { type: "file_change" }) => makeLine(seq, t, {
      type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", `edit-${seq}`, t, body),
    });
    const lines: LogLine[] = [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      done(2, { type: "file_change", fileName: "src/a.ts", additions: 3, deletions: 1, changes: [{ operation: "update", path: "src/a.ts" }] }),
      done(3, { type: "file_change", fileName: "src/a.ts", additions: 1, deletions: 3, changes: [{ operation: "update", path: "src/a.ts" }] }),
      done(4, { type: "file_change", fileName: "src/b.ts", additions: 8, deletions: 2, changes: [{ operation: "update", path: "src/b.ts" }, { operation: "move", path: "src/new.ts", oldPath: "src/old.ts" }] }),
      done(5, { type: "file_change", fileName: "image.bin", changes: [{ operation: "update", path: "image.bin", fileType: "binary" }] }),
      makeLine(6, t, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    const projected = projectGoat2Lines("t", lines);
    expect(projected.undecodable).toEqual([]);
    const [summary] = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs);
    expect(summary!.files.map((file) => file.path)).toEqual(["src/a.ts", "src/b.ts", "src/new.ts", "image.bin"]);
    expect(summary!.files.every((file) => file.additions === undefined && file.deletions === undefined)).toBe(true);
    expect(summary!.files.find((file) => file.path === "image.bin")?.binary).toBe(true);
    expect(summary!.filesTotal).toEqual({ count: 4, additions: undefined, deletions: undefined });
    const [resolved] = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, undefined, [{ turn: 1, runId: "r", status: "ready", capturedAt: t, files: { count: 4, additions: 10, deletions: 5 } }]);
    expect(resolved!.filesTotal).toEqual({ count: 4, additions: undefined, deletions: undefined });
    const withoutBinary = projectGoat2Lines("t", lines.filter((line) => line.seq !== 5));
    const [known] = deriveTurnDiffSummaries(withoutBinary.visibleTurnItems, withoutBinary.runs, undefined, [{ turn: 1, runId: "r", status: "ready", capturedAt: t, files: { count: 3, additions: 10, deletions: 5 } }]);
    expect(known!.filesTotal).toEqual({ count: 3, additions: 10, deletions: 5 });
  });

  it("uses the matching host turn's per-file stats and rejects a different run", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "edit", t, { type: "file_change", fileName: "a.ts", additions: 1, deletions: 1 }) }),
      makeLine(3, t, { type: "run.finished", runId: "r", outcome: "completed" }),
    ]);
    const summary = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs))[0]!;
    const list = { scope: "turn" as const, state: "ready" as const, runId: "r", files: [{ path: "a.ts", previousPath: null, additions: 8, deletions: 3 }, { path: "image.bin", previousPath: null, additions: 0, deletions: 0, binary: true }, { path: "empty.txt", previousPath: null, additions: 0, deletions: 0, binary: false }, { path: "legacy.bin", previousPath: null, additions: 0, deletions: 0 }], totals: { count: 4, additions: 8, deletions: 3 }, turns: [] };
    const updated = turnDiffFromHost(summary, list);
    expect(updated.files[0]).toMatchObject({ path: "a.ts", additions: 8, deletions: 3 });
    expect(updated.files[1]).toMatchObject({ path: "image.bin", additions: undefined, deletions: undefined });
    expect(updated.files[2]).toMatchObject({ path: "empty.txt", additions: 0, deletions: 0 });
    expect(updated.files[3]).toMatchObject({ additions: undefined, deletions: undefined });
    expect(updated.filesTotal).toEqual({ count: 4, additions: undefined, deletions: undefined });
    expect(turnDiffFromHost(summary, { ...list, runId: "other" })).toBe(summary);
  });

  it("keeps a finished answer eligible for host-only changes without inventing a rollback checkpoint", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const projected = projectGoat2Lines("t", [
      makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "final", t, { type: "assistant_message", messageId: "final", text: "Done", streaming: false }) }),
      makeLine(3, t, { type: "run.finished", runId: "r", outcome: "completed" }),
    ]);
    const [summary] = toTimelineTurnDiffSummaries(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs));
    expect(summary).toMatchObject({ checkpointTurnCount: -1, status: "stale", files: [] });
    const list = { scope: "turn" as const, state: "ready" as const, runId: "r", files: [{ path: "command.txt", previousPath: null, additions: 2, deletions: 1 }], totals: { count: 1, additions: 2, deletions: 1 }, turns: [] };
    expect(turnDiffFromHost(summary!, list).files).toMatchObject([{ path: "command.txt", additions: 2, deletions: 1 }]);
  });

  it("builds the v1 compact hierarchy and omits incomplete directory totals", () => {
    const files = Array.from({ length: 26 }, (_, i) => ({ path: `packages/shared/deep/${i % 2 ? "components" : "state"}/file-${i}.${i % 2 ? "tsx" : "ts"}`, kind: "update", additions: i === 0 ? undefined : 2, deletions: i === 0 ? undefined : 1 }));
    const tree = buildTurnDiffTree([...files, { path: "README.md", kind: "update", additions: 1, deletions: 0 }, { path: "LICENSE", kind: "update", additions: 0, deletions: 1 }]);
    expect(tree).toHaveLength(3);
    const directory = tree.find((node) => node.kind === "directory");
    expect(directory).toMatchObject({ name: "packages/shared/deep", stat: null });
    expect(directory?.kind === "directory" && directory.children.map((node) => node.name)).toEqual(["components", "state"]);
  });

  it("caps the expanded preview at 20 files and shows 'Show all N files' to open the Changes panel", () => {
    const openDiff = vi.fn();
    const files = Array.from({ length: 25 }, (_, index) => ({ path: `file-${index}.txt`, kind: "update", additions: 1, deletions: 0 }));
    const host = render(createElement(ChangedFilesCard, { runId: RunId.make("r-preview"), files, totals: { count: 25, additions: 25, deletions: 0 }, allDirectoriesExpanded: false, resolvedTheme: "light", onToggleAllDirectories: vi.fn(), onOpenTurnDiff: openDiff }));
    expect(host.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(host.querySelectorAll("[data-changed-file-row]")).toHaveLength(0);
    act(() => host.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!.click());
    expect(host.querySelectorAll("[data-changed-file-row]")).toHaveLength(20);
    const showAll = host.querySelector<HTMLButtonElement>('[data-changed-files-show-all="r-preview"]');
    expect(showAll?.textContent).toBe("Show all 25 files");
    act(() => showAll!.click());
    expect(openDiff).toHaveBeenCalledWith("r-preview", "file-0.txt");
  });

  it("resets expansion to collapsed when switched to another run and renders Deleted/Renamed/Reverted labels", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { act(() => root.unmount()); container.remove(); };
    const files = [
      { path: "old.ts", kind: "deleted", additions: 0, deletions: 5 },
      { path: "moved.ts", kind: "rename-pure", additions: 0, deletions: 0 },
      { path: "img.png", kind: "added", binary: true },
    ];
    act(() => root.render(createElement(ChangedFilesCard, {
      runId: RunId.make("r-a"),
      files,
      totals: { count: 3, additions: 0, deletions: 5 },
      allDirectoriesExpanded: true,
      resolvedTheme: "light",
      onToggleAllDirectories: vi.fn(),
      onOpenTurnDiff: vi.fn(),
      reverted: true,
    })));
    expect(container.textContent).toContain("3 files changed · Reverted");
    expect(container.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[data-changed-files-toggle="r-a"]')!.click());
    expect(container.querySelector('[data-changed-files-state="tree"]')).not.toBeNull();
    const statuses = [...container.querySelectorAll("[data-changed-file-status]")].map((el) => el.textContent);
    expect(statuses).toEqual(["Renamed", "Deleted"]);
    expect(container.querySelector("[data-changed-file-binary]")?.textContent).toBe("Binary");

    // Switching runId (e.g. thread switch or recycled row) must start collapsed again.
    act(() => root.render(createElement(ChangedFilesCard, {
      runId: RunId.make("r-b"),
      files,
      totals: { count: 3, additions: 0, deletions: 5 },
      allDirectoriesExpanded: true,
      resolvedTheme: "light",
      onToggleAllDirectories: vi.fn(),
      onOpenTurnDiff: vi.fn(),
    })));
    expect(container.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-changed-file-row]")).toHaveLength(0);
  });

  it("retains counts supplied independently of an omitted patch", () => {
    const t = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [makeLine(1, t, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem("t", "r", "edit", t, { type: "file_change", fileName: "app.ts", additions: 2, deletions: 1, patchOmitted: true, changes: [{ operation: "update", path: "app.ts" }] }) }),
      makeLine(3, t, { type: "run.finished", runId: "r", outcome: "completed" })];
    const projected = projectGoat2Lines("t", lines);
    expect(deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs)[0]?.filesTotal).toEqual({ count: 1, additions: 2, deletions: 1 });
  });

  it("labels binary files while retaining zero stats for empty text", () => {
    const host = render(createElement(ChangedFilesCard, {
      runId: RunId.make("r-binary"),
      files: [{ path: "image.png", kind: "modified", binary: true }, { path: "empty.txt", kind: "modified", additions: 0, deletions: 0 }],
      totals: { count: 2 }, allDirectoriesExpanded: false, resolvedTheme: "light",
      onToggleAllDirectories: vi.fn(), onOpenTurnDiff: vi.fn(),
    }));
    expect(host.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-changed-file-row]')).toHaveLength(0);
    act(() => host.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!.click());
    expect(host.querySelector("[data-changed-file-binary]")?.textContent).toBe("Binary");
    const rows = [...host.querySelectorAll("[data-changed-file-row]")];
    expect(rows.find((row) => row.textContent?.includes("empty.txt"))?.textContent).toContain("+0");
  });

  it("ChangedFilesCard lists changed files and triggers onOpenTurnDiff on click", () => {
    const onOpenTurnDiff = vi.fn();
    const host = render(
      createElement(ChangedFilesCard, {
        runId: RunId.make("r-1"),
        files: [
          { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3 },
          { path: "README.md", kind: "modified", additions: 2, deletions: 0 },
        ],
        totals: { count: 2, additions: 14, deletions: 3 },
        allDirectoriesExpanded: true,
        resolvedTheme: "light",
        onToggleAllDirectories: vi.fn(),
        onOpenTurnDiff,
      }),
    );

    expect(host.textContent).toContain("2 files changed");
    const toggle = host.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(host.querySelectorAll('[data-changed-file-row]')).toHaveLength(0);
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(host.querySelector('[data-changed-files-state="tree"]')).not.toBeNull();
    expect(host.querySelector('[data-changed-file-row="README.md"]')).not.toBeNull();
    const fileBtn = host.querySelector<HTMLButtonElement>('[data-changed-file-row="src/app.ts"]');
    expect(fileBtn).not.toBeNull();
    act(() => fileBtn!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-1", "src/app.ts");

    const openAll = host.querySelector<HTMLButtonElement>('[data-open-turn-diff="r-1"]');
    act(() => openAll!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledTimes(2);
    act(() => toggle.click());
    expect(host.querySelector('[data-changed-files-state="collapsed"]')).not.toBeNull();
    expect(host.querySelectorAll('[data-changed-file-row]')).toHaveLength(0);
  });

  it("FileChangeInlineDiff loads host vcs_diff/vcs_patch fallback and calls onOpenTurnDiff", async () => {
    const onOpenTurnDiff = vi.fn();
    const vcsDiff = vi.fn(async () => ({
      scope: "turn" as const,
      state: "ready" as const,
      from: "aaa",
      to: "bbb",
      files: [{ path: "src/app.ts", additions: 1, deletions: 1 }],
      turns: [],
    }));
    const vcsPatch = vi.fn(async () => ({
      patch: "diff --git a/src/app.ts b/src/app.ts\n--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-old\n+new\n",
      truncated: false,
    }));
    const fakeClient = { vcsDiff, vcsPatch, setDocumentHidden: () => {} } as unknown as HostClient;

    const t0 = "2026-11-30T00:00:00.000Z";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: makeItem("t-1", "r-1", "fc-1", t0, {
          type: "file_change",
          fileName: "src/app.ts",
          additions: 1,
          deletions: 1,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-1", lines);
    expect(projected.undecodable).toEqual([]);
    const projectedItem = projected.visibleTurnItems[0]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));

    const host = render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <FileChangeInlineDiff
          threadRef={threadRef}
          projectedItem={projectedItem}
          runId={RunId.make("r-1")}
          workspaceRoot="/repo"
          resolvedTheme="light"
          onOpenTurnDiff={onOpenTurnDiff}
        />
      </HostProvider>,
    );

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(vcsDiff).toHaveBeenCalledWith({
      threadId: "t-1",
      scope: "turn",
      runId: "r-1",
      ignoreWhitespace: expect.any(Boolean),
    });
    expect(vcsPatch).toHaveBeenCalledWith({
      threadId: "t-1",
      from: "aaa",
      to: "bbb",
      paths: ["src/app.ts"],
      ignoreWhitespace: expect.any(Boolean),
    });

    const card = host.querySelector('[data-file-change-inline-diff="src/app.ts"]');
    expect(card).not.toBeNull();
    const openBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Open diff"));
    expect(openBtn).toBeDefined();
    act(() => openBtn!.click());
    expect(onOpenTurnDiff).toHaveBeenCalledWith("r-1", "src/app.ts", undefined);
  });

  it("ChangedFilesCard starts collapsed and can expand and collapse folders", () => {
    const onToggleAll = vi.fn();
    const host = render(
      createElement(ChangedFilesCard, {
        runId: RunId.make("r-2"),
        files: [
          { path: "src/a.ts", kind: "modified", additions: 1, deletions: 0 },
          { path: "lib/b.ts", kind: "modified", additions: 2, deletions: 1 },
        ],
        totals: { count: 2, additions: 3, deletions: 1 },
        allDirectoriesExpanded: false,
        resolvedTheme: "light",
        onToggleAllDirectories: onToggleAll,
        onOpenTurnDiff: vi.fn(),
      }),
    );

    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).toBeNull();
    act(() => host.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!.click());
    const src = [...host.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.includes("src"));
    act(() => src!.click());
    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).not.toBeNull();
    act(() => src!.click());
    expect(host.querySelector('[data-changed-file-row="src/a.ts"]')).toBeNull();
    const expandBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Expand all folders"]');
    expect(expandBtn).not.toBeNull();
    act(() => expandBtn!.click());
    expect(onToggleAll).toHaveBeenCalledTimes(1);
  });

  it("InlineDiffErrorBoundary degrades cleanly to PlainUnifiedPatch when a diff renderer throws", () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    function ThrowingDiff(): never {
      throw new Error("worker failed to initialize");
    }
    try {
      const host = render(
        <InlineDiffErrorBoundary
          resetKey="src/app.ts:light:20"
          fallback={<PlainUnifiedPatch patch={"@@ -1 +1 @@\n-old\n+new"} />}
        >
          <ThrowingDiff />
        </InlineDiffErrorBoundary>,
      );
      const fallback = host.querySelector("[data-plain-unified-patch]");
      expect(fallback).not.toBeNull();
      expect(fallback?.textContent).toContain("-old\n+new");
    } finally {
      errorSpy.mockRestore();
    }
  });

  it("FileChangeInlineDiff renders PlainUnifiedPatch when ownPatch is non-empty but unparseable", () => {
    const onOpenTurnDiff = vi.fn();
    const t0 = "2026-11-30T00:00:00.000Z";
    const rawOwnPatch = "Binary files a/icon.png and b/icon.png differ\n";
    const lines: LogLine[] = [
      makeLine(1, t0, { type: "run.started", runId: "r-bin", inputIds: [], generation: 1, engineRef: null }),
      makeLine(2, t0, {
        type: "item.completed",
        runId: "r-bin",
        engineLocator: null,
        item: makeItem("t-1", "r-bin", "fc-bin", t0, {
          type: "file_change",
          fileName: "assets/icon.png",
          additions: 0,
          deletions: 0,
          patch: rawOwnPatch,
        }),
      }),
    ];
    const projected = projectGoat2Lines("t-1", lines);
    const projectedItem = projected.visibleTurnItems[0]!;
    const threadRef = scopeThreadRef(EnvironmentId.make("goat2-local"), ThreadId.make("t-1"));

    const host = render(
      <FileChangeInlineDiff
        threadRef={threadRef}
        projectedItem={projectedItem}
        runId={RunId.make("r-bin")}
        workspaceRoot="/repo"
        resolvedTheme="light"
        onOpenTurnDiff={onOpenTurnDiff}
      />,
    );

    const fallback = host.querySelector("[data-plain-unified-patch]");
    expect(fallback).not.toBeNull();
    expect(fallback?.textContent).toContain("Binary files a/icon.png and b/icon.png differ");
  });

  it("never falls back to index + 1 on a >10-turn tail window before vcsDiff hostTurns load (Turn 41 cannot resolve to Turn 1)", () => {
    const lines: LogLine[] = [];
    let seq = 1;
    for (let turn = 41; turn <= 52; turn += 1) {
      const runId = `r-${turn}`;
      const ts = `2026-12-01T00:${String(turn - 41).padStart(2, "0")}:00.000Z`;
      lines.push(
        makeLine(seq++, ts, { type: "run.started", runId, inputIds: [`u-${turn}`], generation: 1, engineRef: null }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem("t-tail", runId, `fc-${turn}`, ts, {
            type: "file_change",
            fileName: `/repo/src/f${turn}.ts`,
            additions: 1,
            deletions: 0,
          }),
        }),
        makeLine(seq++, ts, {
          type: "item.completed",
          runId,
          engineLocator: null,
          item: makeItem("t-tail", runId, `a-${turn}`, ts, {
            type: "assistant_message",
            messageId: `a-${turn}`,
            text: `Done ${turn}`,
            streaming: false,
          }),
        }),
        makeLine(seq++, ts, { type: "run.finished", runId, outcome: "completed" }),
      );
    }

    const projected = projectGoat2Lines("t-tail", lines);
    expect(projected.runs).toHaveLength(12);

    // Before vcsDiff loads (hostTurns undefined): checkpointTurnCount must stay undefined, NEVER 1..12.
    const unresolved = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo");
    expect(unresolved).toHaveLength(12);
    expect(unresolved[0]!.runId).toBe("r-41");
    expect(unresolved[0]!.checkpointTurnCount).toBeUndefined();
    expect(unresolved.every((s) => s.checkpointTurnCount === undefined)).toBe(true);
    expect(unresolved.every((s) => s.status !== "ready")).toBe(true);
    // Changed files still remain visible for file-change cards.
    expect(unresolved[0]!.files).toEqual([
      { path: "src/f41.ts", kind: "modified", additions: 1, deletions: 0 },
    ]);

    // Once authoritative hostTurns load, Turn 41..52 resolve to their exact ordinals.
    const hostTurns = Array.from({ length: 12 }, (_, idx) => ({
      turn: 41 + idx,
      runId: `r-${41 + idx}`,
      status: "ready" as const,
      capturedAt: `2026-12-01T00:${String(idx).padStart(2, "0")}:05.000Z`,
      files: { count: 1, additions: 1, deletions: 0 },
    }));
    const resolved = deriveTurnDiffSummaries(projected.visibleTurnItems, projected.runs, "/repo", hostTurns);
    expect(resolved[0]!.runId).toBe("r-41");
    expect(resolved[0]!.checkpointTurnCount).toBe(41);
    expect(resolved[0]!.status).toBe("ready");
    expect(resolved[11]!.runId).toBe("r-52");
    expect(resolved[11]!.checkpointTurnCount).toBe(52);
  });

  it("ChangedFilesCard keeps >=12px text, >=28px rows, and localizes controls for EN and KO", () => {
    try {
      setWebLocaleForTest("ko");
      const files = [
        { path: "src/app.ts", kind: "modified", additions: 4, deletions: 1 },
        { path: "assets/icon.png", kind: "added", binary: true },
      ];
      const host = render(
        createElement(ChangedFilesCard, {
          runId: RunId.make("r-i18n"),
          files,
          totals: { count: 25 },
          allDirectoriesExpanded: true,
          resolvedTheme: "light",
          onToggleAllDirectories: vi.fn(),
          onOpenTurnDiff: vi.fn(),
          reverted: true,
        }),
      );
      expect(host.textContent).toContain("파일 25개 변경됨 · 되돌림");
      act(() => host.querySelector<HTMLButtonElement>('[data-changed-files-header] button')!.click());
      expect(host.querySelector('button[aria-label="모든 폴더 접기"]')).not.toBeNull();
      expect(host.querySelector('button[aria-label="변경 내용 열기"]')).not.toBeNull();
      expect(host.querySelector("[data-changed-file-binary]")?.textContent).toBe("바이너리");
      expect(host.textContent).toContain("파일 25개 모두 보기");
      const card = host.querySelector("[data-changed-files-card]")!;
      expect(card.innerHTML).not.toMatch(/\btext-(?:2|3)xs\b/);
      for (const row of card.querySelectorAll<HTMLButtonElement>("[data-changed-file-row], button[aria-expanded]")) {
        expect(row.className).toContain("h-7");
      }
    } finally {
      setWebLocaleForTest(null);
    }
  });
});
