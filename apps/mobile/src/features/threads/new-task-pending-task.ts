import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  flattenQueuedThreadMessages,
  threadOutboxManager,
  type QueuedThreadMessage,
} from "../../state/thread-outbox";

export function pendingTaskDraftKey(messageId: string): string {
  return `pending-task:${messageId}`;
}

export function findQueuedPendingTask(messageId: string): QueuedThreadMessage | null {
  const message = flattenQueuedThreadMessages(
    appAtomRegistry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom),
  ).find((candidate) => candidate.messageId === messageId);
  return message?.creation !== undefined ? message : null;
}

export function pendingProject(
  editingPendingTask: QueuedThreadMessage | null,
): EnvironmentProject | null {
  const creation = editingPendingTask?.creation;
  if (!editingPendingTask || !creation) {
    return null;
  }
  return {
    environmentId: editingPendingTask.environmentId,
    id: creation.projectId,
    title: creation.projectTitle ?? "Unknown project",
    workspaceRoot: creation.projectCwd ?? "",
    repositoryIdentity: null,
    defaultModelSelection: editingPendingTask.modelSelection ?? null,
    scripts: [],
    createdAt: editingPendingTask.createdAt,
    updatedAt: editingPendingTask.createdAt,
  };
}
