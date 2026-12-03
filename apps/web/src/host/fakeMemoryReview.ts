import type { MemoryDreamPendingApproval } from "./memory.ts";
import { makeFakeMemoryFile, type FakeMemoryFile } from "./fakeMemoryFixtures.ts";
import type { ClientFrame, CommandResult, FrameOf } from "./wire.ts";

type DreamReviewFrame = FrameOf<ClientFrame,
  "memory_dream_resolve" | "memory_approve_pending_l1" | "memory_reject_pending_l1"
>;

export function resolveFakeDreamReview(
  frame: DreamReviewFrame,
  pending: MemoryDreamPendingApproval | null,
  files: Map<string, FakeMemoryFile>,
  now: string,
  onResolved: () => void,
): Omit<CommandResult, "reqId"> {
  const legacy = frame.type === "memory_dream_resolve";
  const approved = legacy ? frame.approve : frame.type === "memory_approve_pending_l1";
  const expectedRunId = legacy ? frame.expectedRunId : frame.runId;
  if (!pending) {
    return { type: "command_result", ok: true, value: legacy
      ? { memoryDreamResolved: false }
      : { memoryPendingL1: { approved, applied: false } } };
  }
  if (expectedRunId !== undefined && expectedRunId !== pending.runId) {
    if (legacy) return { type: "command_result", ok: true, value: { memoryDreamResolved: false } };
    return { type: "command_result", ok: false, error: {
      code: "conflict", reason: "conflict", message: "The pending Memory proposal has changed.", retryable: false,
    } };
  }
  const runId = pending.runId;
  if (approved) applyFakeDreamApproval(files, pending, now);
  const revision = approved ? files.get("MEMORY.md")?.revision : undefined;
  onResolved();
  return { type: "command_result", ok: true, value: legacy
    ? { memoryDreamResolved: true }
    : { memoryPendingL1: { approved, applied: true, runId, ...(revision !== undefined ? { revision } : {}) } } };
}

export function applyFakeDreamApproval(
  files: Map<string, FakeMemoryFile>,
  proposal: MemoryDreamPendingApproval,
  now: string,
): void {
  const existing = files.get("MEMORY.md");
  const nextRevisionNumber = (existing?.revisionNumber ?? 0) + 1;
  files.set("MEMORY.md", makeFakeMemoryFile(
    "MEMORY.md",
    nextRevisionNumber,
    now,
    proposal.proposedContent,
    [{
      revision: `rev-memory-${nextRevisionNumber}`,
      ...(existing?.revision ? { previousRevision: existing.revision } : {}),
      at: now,
      actor: "dream",
      content: proposal.proposedContent,
    }, ...(existing?.history ?? [])],
  ));
}
