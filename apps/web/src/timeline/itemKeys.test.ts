import { describe, expect, it } from "vitest";
import { apply, emptyState, emptyThread, type HostState } from "../host/store.ts";
import { blankCard, FakeHost, item, line, type FakeWorld } from "../host/fakeHost.ts";
import type { HostClient } from "../host/client.ts";
import { fetchTurnItemDetail } from "./hostItems.ts";
import type { HostFrame, LogLine } from "../host/wire.ts";
import { commandOutputSource } from "./commandOutput.ts";
import { hostItemRef, matchesWorkflowWork, parseItemKey, qualifiedItemId } from "./itemKeys.ts";
import { qualifyHistoryId, qualifyHistoryItemId } from "./projectThread.ts";

// Owner P1 2026-11-30: a row of a later run that reused an item id reads its own run's output.
describe("command output of an item id reused by later runs", () => {
  const T = "acp-turn-sess-1:tool:1";
  const at = "2026-11-30T00:00:00Z";
  const ev = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });
  const done = (seq: number, runId: string, output: string) =>
    ev(line(seq, "t", { type: "item.completed", runId, engineLocator: null, item: item("t", runId, T, at, { type: "command_execution", input: "ls", exitCode: 0, output }) }));
  const state = (...frames: HostFrame[]) => frames.reduce((s, f) => apply(s, f).state, { ...emptyState(), threads: { t: emptyThread("t", "s1") } } as HostState);

  it("parses a row id back to the host's item id and its run", () => {
    expect(parseItemKey(T)).toEqual({ itemId: T, runId: null });
    expect(parseItemKey(qualifiedItemId(T, "r2"))).toEqual({ itemId: T, runId: "r2" });
    const work = { driver: "claudeAgent", taskId: "wf", runId: "r2", itemId: T } as const;
    const local = { threadId: "child", driver: work.driver, subagentId: work.taskId, runId: "r2", id: T };
    const fork = (source: string) => ({ ...local, threadId: source, id: qualifyHistoryItemId(source, T, "r2"), runId: qualifyHistoryId(source, "r2") });
    const reused = { ...local, id: qualifiedItemId(T, "r2") };
    expect([local, reused, fork("child"), fork("parent")].map(row => matchesWorkflowWork("child", row, work))).toEqual([true, true, true, false]);
    for (const other of [{ ...work, driver: "codex" as const }, { ...work, taskId: "other" }, { ...work, runId: "r1" }, { ...work, itemId: "other" }]) {
      expect(matchesWorkflowWork("child", reused, other)).toBe(false);
      expect(matchesWorkflowWork("child", fork("child"), other)).toBe(false);
    }
  });

  it("each run's row shows that run's logged output; the plain id is the first run's", () => {
    const s = state(done(1, "r1", "one"), done(2, "r2", "two"), done(3, "r3", "three"));
    expect(commandOutputSource(s, "t", T)).toMatchObject({ kind: "text", text: "one" });
    expect(commandOutputSource(s, "t", qualifiedItemId(T, "r2"))).toMatchObject({ kind: "text", text: "two" });
    expect(commandOutputSource(s, "t", qualifiedItemId(T, "r3"))).toMatchObject({ kind: "text", text: "three" });
  });

  it("a live run's row reads the live output; the earlier run's row keeps its logged one", () => {
    const s = state(done(1, "r1", "one"), ev(line(2, "t", { type: "run.started", runId: "r2", inputIds: [], generation: 1, engineRef: null })),
      { type: "item_started", subId: "s1", threadId: "t", item: item("t", "r2", T, at, { type: "command_execution", input: "ls", exitCode: null, output: null }) },
      { type: "text_append", subId: "s1", threadId: "t", itemId: T, offset: 0, text: "live", streamKind: "command_output" });
    expect(commandOutputSource(s, "t", qualifiedItemId(T, "r2"))).toMatchObject({ kind: "text", text: "live", running: true });
    expect(commandOutputSource(s, "t", T)).toMatchObject({ kind: "text", text: "one", running: false });
  });
});

// Lane E's host half (goat2 ad93259, C5-27): get_turn_item reads one run's copy of an item, so a row names its run.
describe("get_turn_item names the row's run", () => {
  const X = "acp-turn-sess-1:assistant:1";
  const at = "2026-11-30T00:00:00Z";
  const answer = (seq: number, runId: string, text: string): LogLine =>
    line(seq, "t", { type: "item.completed", runId, engineLocator: null, item: item("t", runId, X, at, { type: "assistant_message", messageId: X, text, streaming: false }) });
  const lines = [answer(1, "r1", "one"), answer(2, "r2", "two"), answer(3, "r3", "three")];

  it("a plain row reads the run that first completed the id; a qualified row reads its own run", () => {
    expect(hostItemRef(X, lines)).toEqual({ itemId: X, runId: "r1" });
    expect(hostItemRef(qualifiedItemId(X, "r3"), lines)).toEqual({ itemId: X, runId: "r3" });
    expect(hostItemRef("never-seen", lines)).toEqual({ itemId: "never-seen", runId: null });
  });

  it("each row's expand shows its own run's item, from the demo host as from the real one", async () => {
    const world = { epoch: "e", bots: [], threads: { t: { card: blankCard("t", "user", "T", at, { botId: null, parent: null, model: "m", cwd: "~" }), lines } } } as unknown as FakeWorld;
    const host = new FakeHost(world);
    const sent: unknown[] = [];
    const client = {
      getSnapshot: () => ({ state: { threads: { t: { lines } } } }),
      command: async (frame: Record<string, unknown>) => {
        sent.push(frame);
        const reply = (host as unknown as { run(f: unknown): { ok: boolean; value?: unknown; error?: unknown } }).run({ ...frame, reqId: "q", clientRequestId: "c" + sent.length });
        return reply.ok ? { ok: true, value: reply.value } : { ok: false, error: reply.error };
      },
    } as unknown as HostClient;
    const text = async (key: string) => ((await fetchTurnItemDetail(client, "t", key)).item as unknown as { text: string }).text;
    expect(await text(X)).toBe("one");
    expect(await text(qualifiedItemId(X, "r2"))).toBe("two");
    expect(await text(qualifiedItemId(X, "r3"))).toBe("three");
    expect(sent.map((f) => (f as { runId?: string }).runId)).toEqual(["r1", "r2", "r3"]);
  });
});

// Owner P1 2026-12-01: a finished row whose output the log omitted shows the output this client kept, without a host read.
describe("command output kept by the client", () => {
  const C = "cmd-1";
  const at = "2026-12-01T00:00:00Z";
  const ev2 = (l: LogLine): HostFrame => ({ type: "thread_event", subId: "s1", threadId: "t", line: l });
  const state2 = (...frames: HostFrame[]) => frames.reduce((s, f) => apply(s, f).state, { ...emptyState(), threads: { t: emptyThread("t", "s1") } } as HostState);
  it("serves the kept text for the finished row (no fetch); another run's row still asks the host", () => {
    const s = state2(ev2(line(1, "t", { type: "run.started", runId: "r1", inputIds: [], generation: 1, engineRef: null })),
      { type: "text_append", subId: "s1", threadId: "t", itemId: C, offset: 0, text: "kept\n", streamKind: "command_output" },
      ev2(line(2, "t", { type: "item.completed", runId: "r1", engineLocator: null, item: { ...item("t", "r1", C, at, { type: "command_execution", input: "ls", exitCode: 0, output: null }), outputOmitted: true } as unknown as import("@goat2/contracts-rs").TurnItem })));
    expect(commandOutputSource(s, "t", C)).toMatchObject({ kind: "text", text: "kept\n", running: false });
    expect(commandOutputSource(s, "t", qualifiedItemId(C, "r9"))).toEqual({ kind: "fetch" });
  });
});
