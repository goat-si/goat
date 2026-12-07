import { describe, expect, it } from "vitest";
import type { LogLine } from "@goat2/contracts-rs";
import { applyQueueFoldLine, emptyFold } from "./queueFold.ts";
import {
  applyQueueTrackerLine,
  collectPendingQueuedInputIds,
  createQueueTracker,
  seedQueueTrackerFromFold,
  type QueueInputDraft,
  type QueueTracker,
} from "./queueTracker.ts";
import { foldReplayDigest, seedRange, trackerReplayDigest } from "./testing/queueTraces.ts";

interface Draft extends QueueInputDraft<string> {
  readonly inputId: string;
}
const factory = {
  fromQueuedInput: (q: { readonly inputId: string; readonly text: string; readonly source: { readonly kind: string } }): Draft => ({
    inputId: q.inputId, text: q.text, isChildWake: q.source.kind === "child", cancelled: false, held: false, runId: null, readAt: null,
  }),
  fromAcceptedLine: (line: { readonly inputId: string; readonly text: string; readonly from: { readonly kind: string } }): Draft => ({
    inputId: line.inputId, text: line.text, isChildWake: line.from.kind === "child", cancelled: false, held: false, runId: null, readAt: null,
  }),
};
const parseTime = (value: string): string | null => (Number.isNaN(Date.parse(value)) ? null : new Date(value).toISOString());

let seq = 0;
const line = (body: Record<string, unknown>): LogLine =>
  ({ v: 1, seq: ++seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq)).toISOString(), ...body }) as unknown as LogLine;
const accepted = (inputId: string, extra: Record<string, unknown> = {}) =>
  line({ type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: inputId, clientRequestId: "req-" + inputId, ...extra });

/** Replays lines like the phone's projection: the run in progress and the open resend requests come from the log. */
function replay(lines: readonly LogLine[]): { tracker: QueueTracker; inputs: Map<string, Draft>; pending: string[] } {
  const tracker = createQueueTracker();
  const inputs = new Map<string, Draft>();
  const open = new Set<string>();
  let current: string | null = null;
  for (const l of lines) {
    if (l.type === "request.opened") open.add(l.requestId);
    if (l.type === "request.resolved") open.delete(l.requestId);
    const previous = current;
    if (l.type === "run.started") current = l.runId;
    applyQueueTrackerLine(tracker, l, inputs, l.type === "run.finished" ? previous : current, (id) => open.has(id), l.at, factory, parseTime);
    if (l.type === "run.finished" && current === l.runId) current = null;
  }
  return { tracker, inputs, pending: collectPendingQueuedInputIds(tracker, inputs, new Set()) };
}

describe("queue tracker", () => {
  it("replays seeded traces exactly as the phone's tracker did before the move (frozen digest)", () => {
    // 710fa3b4 was computed from packages/v1/client-runtime/src/goat2/threadProjectionQueue.ts at 6a58c05b5aa (the
    // phone's own tracker, Effect DateTime drafts) over the same 2,000 seeded traces; any change in what the tracker
    // does to its sets, order, drafts or pending ids changes it.
    const digest = trackerReplayDigest<QueueTracker, string, Draft>(
      {
        create: createQueueTracker,
        seed: (tracker, fold, inputs, at) => seedQueueTrackerFromFold(tracker, fold, inputs, at, 0, factory, parseTime),
        apply: (tracker, l, inputs, current, hasPending, at) =>
          applyQueueTrackerLine(tracker, l, inputs, current, hasPending, at, factory, parseTime),
        collect: (tracker, inputs) => collectPendingQueuedInputIds(tracker, inputs, new Set()),
        time: (iso) => iso,
        showTime: (at) => at,
      },
      seedRange(2000),
    );
    expect(digest).toBe("710fa3b4");
  });

  it("keeps queued inputs in order and drops the ones a run reached the engine with", () => {
    const { pending, inputs } = replay([
      accepted("a"), accepted("b"), accepted("c"),
      line({ type: "input.changed", inputId: "c", position: 0 }),
      line({ type: "run.started", runId: "r1", inputIds: ["c"] }),
      line({ type: "item.completed", runId: "r1", item: { id: "m1", type: "assistant_message", text: "ok" } }),
      line({ type: "run.finished", runId: "r1", outcome: "failed" }),
    ]);
    expect(pending).toEqual(["a", "b"]);
    expect(inputs.get("c")?.runId).toBe("r1");
  });

  it("holds an unknown delivery behind resend:<run> and returns it to the front on resend", () => {
    const held = replay([
      accepted("a"), accepted("b"),
      line({ type: "run.started", runId: "r1", inputIds: [] }),
      line({ type: "input.delivered", inputId: "b", runId: "r1", as: "turn", outcome: "unknown" }),
    ]);
    expect(held.tracker.heldByRequest.get("resend:r1")).toEqual(["b"]);
    expect(held.pending).toEqual(["a"]);
    const resent = replay([
      accepted("a"), accepted("b"),
      line({ type: "run.started", runId: "r1", inputIds: [] }),
      line({ type: "input.delivered", inputId: "b", runId: "r1", as: "turn", outcome: "unknown" }),
      line({ type: "request.resolved", requestId: "resend:r1", outcome: "resend" }),
    ]);
    expect(resent.pending).toEqual(["b", "a"]);
    const dropped = replay([
      accepted("a"),
      line({ type: "run.started", runId: "r1", inputIds: [] }),
      line({ type: "input.delivered", inputId: "a", runId: "r1", as: "turn", outcome: "unknown" }),
      line({ type: "request.resolved", requestId: "resend:r1", outcome: "dropped" }),
    ]);
    expect(dropped.pending).toEqual([]);
    expect(dropped.inputs.get("a")?.cancelled).toBe(true);
  });

  it("puts a steer declined in its send window first and an accepted steer the engine cancelled last", () => {
    const { pending } = replay([
      accepted("a"), accepted("b"), accepted("c"),
      line({ type: "run.started", runId: "r1", inputIds: ["a"] }),
      line({ type: "input.steering", inputId: "b", runId: "r1" }),
      line({ type: "input.delivered", inputId: "b", runId: "r1", as: "steer", outcome: "declined" }),
      line({ type: "input.steering", inputId: "c", runId: "r1" }),
      line({ type: "input.delivered", inputId: "c", runId: "r1", as: "steer", outcome: "accepted" }),
      line({ type: "input.delivered", inputId: "c", runId: "r1", as: "steer", outcome: "declined" }),
    ]);
    expect(pending).toEqual(["b", "c"]);
  });

  it("shows an admitted start as sent on an idle thread, and queued while it waits behind a run", () => {
    expect(replay([accepted("a", { startsRun: true })]).pending).toEqual([]);
    const behind = replay([
      accepted("a"),
      line({ type: "run.started", runId: "r1", inputIds: ["a"] }),
      accepted("b", { startsRun: true }),
      line({ type: "item.completed", runId: "r1", item: { id: "m1", type: "assistant_message", text: "ok" } }),
      line({ type: "run.finished", runId: "r1", outcome: "interrupted" }),
    ]);
    expect(behind.pending).toEqual(["b"]);
  });

  it("pins the phone's policy: a run that finished completed drops its inputs even if it never reached the engine", () => {
    // Divergence (devlog 2026-12-07-goat2-client-s2 "Queue divergences", owner question): fold.rs:790-806 and the
    // web's deriveThread keep them queued (or hold them when resend:<run> is open); the phone drops them.
    const { pending } = replay([
      accepted("a"),
      line({ type: "run.started", runId: "r1", inputIds: ["a"] }),
      line({ type: "run.finished", runId: "r1", outcome: "completed" }),
    ]);
    expect(pending).toEqual([]);
  });
});

describe("queue fold", () => {
  it("folds seeded traces exactly as the phone's evicted-line fold did before the move (frozen digest)", () => {
    // 3ef264de: computed from applyEvictedQueueFoldLine in threadProjectionQueue.ts at 6a58c05b5aa.
    expect(foldReplayDigest(applyQueueFoldLine, emptyFold, seedRange(2000))).toBe("3ef264de");
  });

  it("holds a run's inputs behind resend:<run> when its outcome is unknown and returns them on resend", () => {
    let fold = emptyFold();
    for (const l of [
      accepted("a"), accepted("b"),
      line({ type: "run.started", runId: "r1", inputIds: ["a"] }),
      line({ type: "run.finished", runId: "r1", outcome: "unknown" }),
    ]) fold = applyQueueFoldLine(fold, l);
    expect(fold.queuedInputs.map((q) => q.inputId)).toEqual(["b"]);
    expect(fold.heldInputs).toEqual([{ requestId: "resend:r1", runId: "r1", inputs: [expect.objectContaining({ inputId: "a" })] }]);
    fold = applyQueueFoldLine(fold, line({ type: "request.resolved", requestId: "resend:r1", outcome: "resend" }));
    expect(fold.queuedInputs.map((q) => q.inputId)).toEqual(["a", "b"]);
    expect(fold.heldInputs).toEqual([]);
  });

  it("pins the phone's policy: completed before the engine drops the run's inputs (fold.rs keeps them)", () => {
    let fold = emptyFold();
    for (const l of [
      accepted("a"),
      line({ type: "run.started", runId: "r1", inputIds: ["a"] }),
      line({ type: "run.finished", runId: "r1", outcome: "completed" }),
    ]) fold = applyQueueFoldLine(fold, l);
    expect(fold.queuedInputs).toEqual([]);
    expect(fold.activeRunId).toBeNull();
  });
});
