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
