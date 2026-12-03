import { describe, expect, it } from "vitest";
// P3-R: a command row's output for v1's CommandOutputPanel from GOAT 2's host state (seam commandOutput.ts).
import { line, item } from "../../../../host/fakeHost.ts";
import { emptyState, type HostState } from "../../../../host/store.ts";
import { advanceOutput, commandOutputSource } from "./commandOutput.ts";

const cmd = (id: string, body: Record<string, unknown>) => item("t", "r1", id, "2026-11-28T01:00:00Z", { type: "command_execution", input: "make", ...body } as never);
function state(f: (s: HostState) => void): HostState {
  const s = emptyState();
  (s.threads as Record<string, unknown>).t = { lines: [], running: {}, streaming: {}, streamKinds: {} };
  f(s);
  return s;
}

describe("commandOutputSource", () => {
  it("running: live text while it runs, empty before the first chunk", () => {
    expect(commandOutputSource(state((s) => { s.threads.t!.running = { c: cmd("c", {}) }; }), "t", "c")).toEqual({ kind: "text", text: "", running: true });
    const live = state((s) => { s.threads.t!.running = { c: cmd("c", {}) }; s.toolOutput = { t: { c: { kind: "command_output", text: "hello" } } }; });
    expect(commandOutputSource(live, "t", "c")).toEqual({ kind: "text", text: "hello", running: true });
  });
  it("finished: the logged output, or ask the host when the log omitted it", () => {
    const logged = state((s) => { s.threads.t!.lines = [line(1, "2026-11-28T01:00:01Z", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c", { output: "done\n" }) })]; });
    expect(commandOutputSource(logged, "t", "c")).toEqual({ kind: "text", text: "done\n", running: false });
    const omitted = state((s) => { s.threads.t!.lines = [line(1, "2026-11-28T01:00:01Z", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c", { outputOmitted: true }) })]; });
    expect(commandOutputSource(omitted, "t", "c")).toEqual({ kind: "fetch" });
  });
  it("uses the child's live output and never borrows it for a colliding inherited item", () => {
    const s = state((current) => {
      current.threads.t!.running = { c: cmd("c", {}) };
      current.toolOutput = { t: { c: { kind: "command_output", text: "child live" } } };
      current.threads.t!.inherited = { status: "resolved", segments: [{ threadId: "parent", epoch: "e", through: 1, contextLines: [], lines: [line(1, "2026-11-28T01:00:01Z", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c", { output: "parent output" }) })] }] };
    });
    const child = { ownerThreadId: "t", address: { sourceThreadId: "t", originalItemId: "c", originalRunId: "r1" } };
    const parent = { ownerThreadId: "t", address: { sourceThreadId: "parent", originalItemId: "c", originalRunId: "r1" } };
    expect(commandOutputSource(s, "t", "qualified-child", child)).toEqual({ kind: "text", text: "child live", running: true });
    expect(commandOutputSource(s, "parent", "qualified-parent", parent)).toEqual({ kind: "text", text: "parent output", running: false });
  });
});

describe("advanceOutput", () => {
  it("feeds only the new tail and keeps the same view when nothing changed", () => {
    const a = advanceOutput(null, "one\n", true);
    expect(a.output.text).toContain("one");
    const same = advanceOutput({ text: "one\n", view: a }, "one\n", true);
    expect(same).toBe(a);
    const b = advanceOutput({ text: "one\n", view: a }, "one\ntwo\n", true);
    expect(b.output.text).toContain("two");
    const done = advanceOutput({ text: "one\ntwo\n", view: b }, "one\ntwo\n", false);
    expect(done.running).toBe(false);
    expect(done.output).toBe(b.output);
  });
  it("a stream whose start the host did not keep shows as truncated, and after its start moves on only new text is fed", () => {
    const a = advanceOutput(null, "line 1\nline 2\n", true, 500);
    expect(a.output.truncated).toBe(true);
    expect(a.output.text).toContain("line 2");
    // The kept tail moved on (base 507: "line 1" and its newline dropped) and grew: only "line 3" is new.
    const b = advanceOutput({ text: "line 1\nline 2\n", view: a, base: 500 }, "line 2\nline 3\n", true, 507);
    expect(b.output.text).toContain("line 3");
    expect(b.output.text.match(/line 2/g)?.length).toBe(1);
    expect(b.output.truncated).toBe(true);
    // Unchanged text and base: the same view.
    expect(advanceOutput({ text: "line 2\nline 3\n", view: b, base: 507 }, "line 2\nline 3\n", true, 507)).toBe(b);
    // A whole stream is not truncated.
    expect(advanceOutput(null, "all\n", false).output.truncated).toBe(false);
  });
  it("the finished command's whole output after a live tail is built again, so a color set before the tail applies (tail review P1)", () => {
    const head = "[31mred start\n";
    const tail = "line 2\nline 3\n";
    const live = advanceOutput(null, tail, true, head.length);
    expect(live.output.truncated).toBe(true);
    const whole = head + tail + "done\n";
    const done = advanceOutput({ text: tail, view: live, base: head.length }, whole, false, 0);
    expect(done.output).toEqual(advanceOutput(null, whole, false).output);
    expect(done.output.truncated).toBe(false);
  });
  it("a replacement that changes earlier text while its last 256 units match is built again (rev; tail review round 2 P1)", () => {
    const end = "k".repeat(300);
    const shown = advanceOutput(null, "wrong start\n" + end, true);
    // The host replaced the output (rev 1): same last units, grown, with a corrected start.
    const fixed = "right start\n" + end + "more\n";
    const next = advanceOutput({ text: "wrong start\n" + end, view: shown }, fixed, true, 0, 1);
    expect(next.output).toEqual(advanceOutput(null, fixed, true).output);
    expect(next.output.text).not.toContain("wrong");
  });
});

describe("commandOutputFamily (the atom a mounted panel reads)", () => {
  it("never fetches before the view is caught up, and a stale reply never replaces a live stream", async () => {
    const { appAtomRegistry } = await import("../../../rpc/atomRegistry");
    const { timelineHostAtom } = await import("./hostItems.ts");
    const { commandOutputFamily, commandOutputKey } = await import("./commandOutput.ts");
    const { AsyncResult } = await import("effect/reactivity");
    let current = state((s) => { s.threads.t!.caughtUp = false; s.threads.t!.lines = [line(1, "2026-11-28T01:00:01Z", { type: "item.completed", runId: "r1", engineLocator: null, item: cmd("c", { outputOmitted: true }) })]; });
    const listeners = new Set<() => void>();
    const asked: Array<(v: unknown) => void> = [];
    const client = {
      getSnapshot: () => ({ state: current }),
      subscribe: (cb: () => void) => { listeners.add(cb); return () => listeners.delete(cb); },
      command: () => new Promise((resolve) => asked.push(resolve)),
    };
    const set = (f: (s: HostState) => void) => { const next = structuredClone(current); f(next); current = next; for (const cb of listeners) cb(); };
    appAtomRegistry.set(timelineHostAtom, client as never);
    const atom = commandOutputFamily(commandOutputKey("t", "c"));
    const seen: unknown[] = [];
    const stop = appAtomRegistry.subscribe(atom, (v) => seen.push(v), { immediate: true });
    expect(asked).toHaveLength(0); // replay not caught up: no request
    set((s) => { s.threads.t!.caughtUp = true; });
    expect(asked).toHaveLength(1); // caught up and omitted: ask the host
    // A reset's replay brings the row back running with live output before the reply.
    set((s) => { s.threads.t!.lines = []; s.threads.t!.running = { c: cmd("c", {}) }; s.toolOutput = { t: { c: { kind: "command_output", text: "live\n" } } }; });
    const live = appAtomRegistry.get(atom);
    expect(AsyncResult.isSuccess(live) && live.value.output.text).toContain("live");
    asked[0]!({ ok: false, error: { code: "x", reason: "not_available", message: "no session", retryable: false } });
    await new Promise((r) => setTimeout(r, 0));
    expect(appAtomRegistry.get(atom)).toBe(live); // the stale refusal was dropped
    stop();
    appAtomRegistry.set(timelineHostAtom, null);
  });
});
