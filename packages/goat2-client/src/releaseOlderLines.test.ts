import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { apply, emptyState, emptyThread, releaseOlderLines, type HostState, type ThreadView } from "./hostStore.ts";
import { MAX_LIVE_THREAD_LINES } from "./liveLineWindow.ts";

const at = "2026-12-23T00:00:00.000Z";
/** Finished runs of one item each, a checkpoint after every tenth, from seq on. */
function runs(count: number, seq: number): LogLine[] {
  const lines: unknown[] = [];
  const push = (event: object) => lines.push({ v: 1, seq: seq++, at, ...event });
  for (let n = 0; n < count; n++) {
    const runId = "r" + seq;
    push({ type: "run.started", runId, inputIds: [], generation: 1, engineRef: null });
    push({ type: "item.completed", runId, engineLocator: null, item: { id: "i" + seq, type: "assistant_message", text: "done" } });
    push({ type: "run.finished", runId, outcome: "completed" });
    if (n % 10 === 9) push({ type: "checkpoint", card: {}, fold: { queuedInputs: [], heldInputs: [], openRequests: [] } });
  }
  return lines as LogLine[];
}
const held = (patch: Partial<ThreadView>): HostState => ({ ...emptyState(), threads: { t: { ...emptyThread("t", "s"), caughtUp: true, ...patch } } });
const stream = (state: HostState, lines: readonly LogLine[]) =>
  lines.reduce((next, line) => apply(next, { type: "thread_event", subId: "s", threadId: "t", line }).state, state);

describe("releaseOlderLines", () => {
  it("brings the live window back after older lines were loaded, and keeps it for what streams next", () => {
    const loaded = held({ lines: runs(900, 1), loadedOlder: true });
    const grown = stream(loaded, runs(100, 10_000));
    expect(grown.threads.t!.lines.length).toBeGreaterThan(3_000);
    const released = releaseOlderLines(grown, "t");
    const view = released.threads.t!;
    expect(view.lines.length).toBeLessThanOrEqual(MAX_LIVE_THREAD_LINES);
    expect(view.lines.at(-1)).toBe(grown.threads.t!.lines.at(-1));
    expect(view).toMatchObject({ loadedOlder: false, hasOlder: true, childHasOlder: true });
    expect(stream(released, runs(600, 20_000)).threads.t!.lines.length).toBeLessThanOrEqual(MAX_LIVE_THREAD_LINES + 40);
  });

  it("only lifts the mark on a short thread, and leaves one alone that is reading a page", () => {
    const short = held({ lines: runs(20, 1), loadedOlder: true, hasOlder: false });
    const released = releaseOlderLines(short, "t").threads.t!;
    expect(released.lines).toBe(short.threads.t!.lines);
    expect(released).toMatchObject({ loadedOlder: false, hasOlder: false });
    for (const busy of [{ pageReqId: "p" }, { backfillReqId: "b" }, { foldPages: { r: { reqId: "f", base: "f", before: 9 } } }]) {
      const state = held({ lines: runs(900, 1), loadedOlder: true, ...busy } as Partial<ThreadView>);
      expect(releaseOlderLines(state, "t")).toBe(state);
    }
    const never = held({ lines: runs(20, 1) });
    expect(releaseOlderLines(never, "t")).toBe(never);
    expect(releaseOlderLines(never, "gone")).toBe(never);
  });
});
