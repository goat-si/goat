// Shared golden vectors with crates/goat2-client-core. crates/goat2-client-core/tests/fixtures/queue-fold.json runs here
// through queueFold.ts and in Rust through crates/goat2-client-core/tests/queue_fold_golden.rs.
import type { Fold, LogLine, QueuedInput } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { applyQueueFoldLine, emptyFold, queueRows } from "./queueFold.ts";
import { replaySharedGolden } from "./testing/sharedGolden.test-utils.ts";

const ids = (inputs: readonly QueuedInput[] | undefined) => (inputs ?? []).map((input) => input.inputId).join(",");

/** What a client shows of the fold, on one line. */
function shown(fold: Fold): string {
  const { queued, starting } = queueRows(fold);
  const resends = fold.openRequests.filter((request) => request.kind === "resend");
  return [
    "run=" + (fold.activeRunId ?? ""),
    "engine=" + fold.activeRunReachedEngine,
    "last=" + (fold.lastRunOutcome ?? ""),
    "queued=" + ids(queued),
    "starting=" + ids(starting),
    "pending=" + ids(fold.pendingSteers),
    "steered=" + ids(fold.steeredInputs),
    "resend=" + resends.map((r) => r.requestId + "[" + ids(fold.heldInputs.find((h) => h.requestId === r.requestId)?.inputs) + "]").join(","),
    "requests=" + fold.openRequests.map((request) => request.requestId).join(","),
  ].join(" ");
}

function replayLines(input: { readonly fold: Fold | null; readonly lines: readonly LogLine[] }): readonly string[] {
  let fold = input.fold ?? emptyFold();
  return [shown(fold), ...input.lines.map((line) => shown((fold = applyQueueFoldLine(fold, line))))];
}

const answers = await replaySharedGolden("tests/fixtures/queue-fold.json", { chosen: replayLines, random: replayLines });

describe("queue fold golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
