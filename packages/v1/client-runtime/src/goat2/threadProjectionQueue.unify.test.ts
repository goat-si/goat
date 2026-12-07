// The phone's queue is the host's fold (owner decision 2026-12-07, devlog 2026-12-08-goat2-client-s4-queue-unify):
// over seeded traces its projected queue rows and the reorder payload are exactly what the shared @goat2/client fold
// (checked against crates/goat2-thread-store/src/fold.rs by its oracle digests) gives. The web checks its rows against
// the same function (apps/web deriveThread.queueUnify.test.ts), so phone and Web agree.
import { describe, expect, it } from "@effect/vitest";
import { createQueueReplay, pendingQueuedInputs, queueRows } from "@goat2/client";
import { generateQueueTrace, seedRange } from "@goat2/client/testing";
import { isKnownTurnItem, type LogLine, type ThreadCard } from "@goat2/contracts-rs";
import { emptyThreadState, projectGoat2Thread, type Goat2ThreadState } from "./threadProjection.ts";
import { deriveGoat2PendingQueueIds } from "./threadProjectionQueue.ts";

const AT = "2026-12-01T00:00:00.000Z";
const card: ThreadCard = {
  id: "t-trace", kind: "human", title: "Trace", projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/w" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "ep-1", appliedSeq: 1, cardSeq: 1,
};

function stateOf(trace: ReturnType<typeof generateQueueTrace>): Goat2ThreadState {
  // Checkpoint lines carry the card the host wrote with them.
  const lines = trace.lines.map((l) => (l.type === "checkpoint" ? ({ ...l, card } as LogLine) : l));
  return {
    ...emptyThreadState("t-trace"),
    caughtUp: true,
    lines,
    checkpointFold: trace.checkpointFold,
    checkpointFoldSeq: trace.checkpointFoldSeq,
  };
}

describe("phone queue = shared fold", () => {
  const line = (seq: number, body: Record<string, unknown>): LogLine =>
    ({ v: 1, seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq)).toISOString(), ...body }) as unknown as LogLine;
  const heldSteer = [
    line(1, { type: "input.accepted", inputId: "in-a", from: { kind: "user" }, mode: "followup", text: "task", clientRequestId: "c-a" }),
    line(2, { type: "run.started", runId: "run-1", inputIds: ["in-a"], generation: 1, engineRef: null }),
    line(3, { type: "run.accepted", runId: "run-1", engineTurnRef: { driver: "codex", id: "turn-1" } }),
    line(4, { type: "input.accepted", inputId: "in-s", from: { kind: "user" }, mode: "steer", text: "also this", clientRequestId: "c-s" }),
    line(5, { type: "input.steering", inputId: "in-s", runId: "run-1" }),
    line(6, { type: "run.finished", runId: "run-1", outcome: "completed" }),
  ];
  const project = (lines: LogLine[]) => projectGoat2Thread({ ...emptyThreadState("t-trace"), caughtUp: true, lines });

  it("offers resend/drop for a steer the fold holds at its run's end, with no request.opened line", () => {
    const held = project(heldSteer);
    expect(held.runtimeRequests.find((r) => r.id === "resend:run-1")).toMatchObject({ status: "pending" });
    expect(held.turnItems.some((i) => i.type === "user_message" && i.messageId === "in-s")).toBe(false);

    const resent = project([...heldSteer, line(7, { type: "request.resolved", requestId: "resend:run-1", outcome: "resend" })]);
    expect(resent.runtimeRequests.find((r) => r.id === "resend:run-1")?.status).not.toBe("pending");
    expect(resent.runs.filter((r) => r.status === "queued").map((r) => r.id)).toEqual(["in-s"]);

    const dropped = project([...heldSteer, line(7, { type: "request.resolved", requestId: "resend:run-1", outcome: "dropped" })]);
    expect(dropped.runtimeRequests.find((r) => r.id === "resend:run-1")?.status).not.toBe("pending");
    expect(dropped.runs.filter((r) => r.status === "queued")).toEqual([]);
    expect(dropped.turnItems.some((i) => i.type === "user_message" && i.messageId === "in-s")).toBe(false);
  });

  it("keeps the fold's first time when the host's own request.opened follows", () => {
    const first = project(heldSteer).runtimeRequests.find((r) => r.id === "resend:run-1");
    const explicit = project([
      ...heldSteer,
      line(7, { type: "request.opened", requestId: "resend:run-1", runId: "run-1", itemId: null, kind: "resend", summary: "Host wording" }),
    ]).runtimeRequests.find((r) => r.id === "resend:run-1");
    expect(explicit?.status).toBe("pending");
    expect(explicit?.createdAt).toEqual(first?.createdAt);
  });

  it("offers resend/drop again when the fold reopens a run's resend request after an earlier one was answered", () => {
    const reopened = [
      line(1, { type: "input.accepted", inputId: "in-a", from: { kind: "user" }, mode: "followup", text: "task", clientRequestId: "c-a" }),
      line(2, { type: "run.started", runId: "run-1", inputIds: ["in-a"], generation: 1, engineRef: null }),
      line(3, { type: "run.accepted", runId: "run-1", engineTurnRef: { driver: "codex", id: "turn-1" } }),
      line(4, { type: "input.accepted", inputId: "in-s1", from: { kind: "user" }, mode: "steer", text: "first steer", clientRequestId: "c-s1" }),
      line(5, { type: "input.steering", inputId: "in-s1", runId: "run-1" }),
      line(6, { type: "input.delivered", inputId: "in-s1", runId: "run-1", as: "steer", outcome: "unknown" }),
      line(7, { type: "request.resolved", requestId: "resend:run-1", outcome: "dropped" }),
      line(8, { type: "input.accepted", inputId: "in-s2", from: { kind: "user" }, mode: "steer", text: "second steer", clientRequestId: "c-s2" }),
      line(9, { type: "input.steering", inputId: "in-s2", runId: "run-1" }),
      line(10, { type: "run.finished", runId: "run-1", outcome: "completed" }),
    ];
    const held = project(reopened);
    expect(held.runtimeRequests.find((r) => r.id === "resend:run-1")).toMatchObject({ status: "pending" });
    expect(held.turnItems.some((i) => i.type === "user_message" && i.messageId === "in-s2")).toBe(false);
    const resent = project([...reopened, line(11, { type: "request.resolved", requestId: "resend:run-1", outcome: "resend" })]);
    expect(resent.runtimeRequests.find((r) => r.id === "resend:run-1")?.status).not.toBe("pending");
    expect(resent.runs.filter((r) => r.status === "queued").map((r) => r.id)).toEqual(["in-s2"]);
    const dropped = project([...reopened, line(11, { type: "request.resolved", requestId: "resend:run-1", outcome: "dropped" })]);
    expect(dropped.runtimeRequests.find((r) => r.id === "resend:run-1")?.status).not.toBe("pending");
    expect(dropped.runs.filter((r) => r.status === "queued")).toEqual([]);
  });

  it("projects the shared fold's queue rows and reorder payload over 5,000 seeded traces", () => {
    const problems: string[] = [];
    for (const seed of seedRange(5000)) {
      const trace = generateQueueTrace(seed, 40);
      const replay = createQueueReplay(trace);
      for (const l of trace.lines) replay.apply(l);
      const fold = replay.finish().fold;
      const state = stateOf(trace);
      // An input with its own user_message item is drawn by that item (the phone's display rule).
      const covered = new Set<string>();
      for (const l of trace.lines) {
        if (l.type === "item.completed" && isKnownTurnItem(l.item) && l.item.type === "user_message") covered.add(l.item.messageId);
      }
      const wantRows = queueRows(fold).queued.map((q) => q.inputId).filter((id) => !covered.has(id));
      const projection = projectGoat2Thread(state);
      const gotRows = projection.runs
        .filter((r) => r.status === "queued")
        .sort((a, b) => (a.queuePosition ?? 0) - (b.queuePosition ?? 0))
        .map((r) => r.id);
      // A steer-mode row while a run is active is handed to that run as a steer by both surfaces (web steering
      // 'accepted' phase + host/steerHandoff.ts, phone steerHandoff): compare the other rows exactly, and those only
      // for not appearing where the fold has none.
      // The phone reads the last mode the log wrote for an input (also an edit the fold ignored), the web the fold's.
      const lastMode = new Map<string, string>();
      for (const l of trace.lines) if ((l.type === "input.accepted" || l.type === "input.changed") && l.mode !== undefined) lastMode.set(l.inputId, l.mode);
      const steerHandoff = new Set(
        fold.activeRunId === null
          ? []
          : queueRows(fold).queued.filter((q) => q.mode === "steer" || lastMode.get(q.inputId) === "steer").map((q) => q.inputId),
      );
      const strip = (rows: string[]) => JSON.stringify(rows.filter((id) => !steerHandoff.has(id)));
      if (strip(gotRows) !== strip(wantRows) || gotRows.some((id) => !wantRows.includes(id))) {
        problems.push("seed " + seed + " rows " + JSON.stringify(gotRows) + " != " + JSON.stringify(wantRows));
      }
      const pending = pendingQueuedInputs(fold).map((q) => q.inputId);
      if (JSON.stringify(deriveGoat2PendingQueueIds(state)) !== JSON.stringify(pending)) problems.push("seed " + seed + " pending");
    }
    expect(problems.slice(0, 5)).toEqual([]);
  }, 300_000);
});
