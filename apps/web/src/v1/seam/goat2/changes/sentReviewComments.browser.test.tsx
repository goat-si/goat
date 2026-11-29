// P3-D slice 4 follow-up: a message sent with Changes tab line comments shows them as chips in the person's own
// message (the lifted TimelineUserMessageRow upgrades the legacy <review_comment> blocks; the seam chip draws them).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { line } from "../../../../host/fakeHost.ts";
import type { LogLine } from "../../../../host/wire.ts";
import type { ReviewCommentContext } from "../../../reviewCommentContext";
import { V1Boundary, V1ThreadTimeline } from "../surfaces";
import { messageWithReviewComments } from "./threadReviewComments";

// Load-tolerant waits (a full parallel suite on a loaded Mac took over 5 s for the lazy panel chunk; lane C report):
// every poll may wait 30 s and a test 90 s, so a slow machine only waits longer.
vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const comment = (id: string, rangeLabel: string, text: string): ReviewCommentContext => ({
  id, sectionId: "turn:run-1", sectionTitle: "Turn 1", filePath: "src/a.ts", startIndex: 4, endIndex: 4,
  rangeLabel, text, diff: "+const a = 2;",
});

it("shows the comments a message was sent with as chips beside its text", async () => {
  const at = (s: number) => new Date(Date.parse("2026-11-29T01:00:00.000Z") + s * 1000).toISOString();
  const lines: LogLine[] = [
    line(1, at(1), { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup",
      text: messageWithReviewComments("Please fix these", [comment("c1", "+4", "Rename this"), comment("c2", "-2", "Keep")]), clientRequestId: "c-i1" }),
    line(2, at(2), { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null }),
    line(3, at(3), { type: "run.finished", runId: "r1", outcome: "completed" }),
    line(4, at(4), { type: "input.accepted", inputId: "i2", from: { kind: "user" }, mode: "followup",
      text: messageWithReviewComments("", [comment("c3", "+7", "Only a comment")]), clientRequestId: "c-i2" }),
    line(5, at(5), { type: "run.started", runId: "r2", inputIds: ["i2"], generation: 1, engineRef: null }),
    line(6, at(6), { type: "run.finished", runId: "r2", outcome: "completed" }),
  ];
  const row = document.createElement("div");
  row.style.cssText = "display:flex;flex-direction:column;width:900px;height:700px";
  document.body.append(row);
  const root = createRoot(row);
  await act(async () => root.render(
    <V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}>
      <div className="relative flex min-h-0 flex-1 flex-col bg-background">
        <V1ThreadTimeline threadId="t-comments" lines={lines} streaming={{}} onOpenThread={() => {}} />
      </div>
    </V1Boundary>,
  ));
  const chips = () => [...row.querySelectorAll<HTMLElement>("[data-review-comment-reference]")].map((n) => n.getAttribute("aria-label"));
  await expect.poll(chips).toEqual(["Review comment, a.ts L4", "Review comment, a.ts L2 (before)", "Review comment, a.ts L7"]);
  expect(row.textContent).toContain("Please fix these");
  expect(row.textContent).not.toContain("<review_comment");
  expect(row.textContent).not.toContain("Rename this");
  await act(async () => root.unmount());
  row.remove();
});
