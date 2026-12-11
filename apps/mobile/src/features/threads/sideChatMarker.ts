import { decodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";

/** The thread a side chat belongs to, when the device holds it as a live thread. */
export interface SideChatParent {
  readonly environmentId: string;
  readonly threadId: string;
  readonly title: string;
}

/**
 * Null for a thread that is not a side chat, including a subagent that copied its parent's side
 * chat link. Otherwise the parent to link, or no parent when its shell is missing, not loaded yet,
 * archived, deleted or from another environment or machine.
 */
export function sideChatMarker(
  thread: {
    readonly id?: string;
    readonly environmentId: string;
    readonly sideChatOf?: string | null;
    readonly lineage: { readonly relationshipToParent: string | null };
  },
  candidate: {
    readonly environmentId: string;
    readonly id: string;
    readonly title: string;
    readonly archivedAt: string | null;
    readonly deletedAt?: string | null;
  } | null,
): { readonly parent: SideChatParent | null } | null {
  if (thread.sideChatOf == null || thread.lineage.relationshipToParent === "subagent") return null;
  const sameMachine =
    thread.id === undefined ||
    (decodeRemoteMachineThreadId(thread.id)?.nodeId ?? null) ===
      (decodeRemoteMachineThreadId(candidate?.id ?? "")?.nodeId ?? null);
  const live =
    candidate !== null &&
    sameMachine &&
    candidate.environmentId === thread.environmentId &&
    candidate.id === thread.sideChatOf &&
    candidate.archivedAt === null &&
    candidate.deletedAt == null;
  return {
    parent: live
      ? { environmentId: candidate.environmentId, threadId: candidate.id, title: candidate.title }
      : null,
  };
}

export type SideChatParentTone = "active" | "attention" | "idle" | "error";

/**
 * What a side chat's header says its main thread is doing right now. Lifted verbatim from GOAT 1
 * web apps/web/src/components/sideChat/sideChat.logic.ts:51-80 (916b5ccc1b2).
 */
export function sideChatParentStatus(
  parent: Pick<
    EnvironmentThreadShell,
    "runtime" | "latestRun" | "hasPendingApprovals" | "hasPendingUserInput" | "goal"
  >,
): { readonly label: string; readonly tone: SideChatParentTone } {
  if (parent.hasPendingApprovals) return { label: "Needs approval", tone: "attention" };
  if (parent.hasPendingUserInput) return { label: "Needs input", tone: "attention" };
  switch (parent.runtime?.status) {
    case "preparing":
    case "queued":
    case "starting":
      return { label: "Starting", tone: "active" };
    case "running":
    case "waiting":
      return { label: "Working", tone: "active" };
  }
  if (parent.goal?.status === "paused") return { label: "Goal paused", tone: "attention" };
  switch (parent.latestRun?.status) {
    case "interrupted":
      return { label: "Interrupted", tone: "idle" };
    case "failed":
      return { label: "Failed", tone: "error" };
    default:
      return { label: "Idle", tone: "idle" };
  }
}
