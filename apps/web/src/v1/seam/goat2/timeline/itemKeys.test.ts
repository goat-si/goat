import { describe, expect, it } from "vitest";
import { apply, emptyState, emptyThread, type HostState } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import type { HostFrame, LogLine } from "../../../../host/wire.ts";
import { commandOutputSource } from "./commandOutput.ts";
import { parseItemKey, qualifiedItemId } from "./itemKeys.ts";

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
