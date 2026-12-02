import type { MemoryDreamPendingApproval } from "./memory.ts";
import { makeFakeMemoryFile, type FakeMemoryFile } from "./fakeMemoryFixtures.ts";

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
