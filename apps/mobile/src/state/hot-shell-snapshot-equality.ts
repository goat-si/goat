import type { HotShellSnapshot } from "../persistence/hot-shell-store";

function sameRecordValues(
  left: Readonly<Record<string, string>>,
  right: Readonly<Record<string, string>>,
): boolean {
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    if (!Object.hasOwn(right, key) || left[key] !== right[key]) return false;
  }
  return true;
}

/** Structural comparison of two hot-shell snapshots ignoring `savedAt` to avoid no-op atom churn. */
export function sameHotShellSnapshotContent(
  left: HotShellSnapshot | null,
  right: HotShellSnapshot | null,
): boolean {
  if (left === right) return true;
  if (left === null || right === null) return false;
  if (
    left.schemaVersion !== right.schemaVersion ||
    left.lastRoute !== right.lastRoute ||
    left.activeMachineId !== right.activeMachineId ||
    left.outboxCount !== right.outboxCount ||
    left.inboxCounts.needsYou !== right.inboxCounts.needsYou ||
    left.inboxCounts.unread !== right.inboxCounts.unread ||
    left.inboxCounts.pendingApprovals !== right.inboxCounts.pendingApprovals ||
    left.machines.length !== right.machines.length ||
    left.cards.length !== right.cards.length ||
    left.pinnedBots.length !== right.pinnedBots.length
  ) {
    return false;
  }
  for (let i = 0; i < left.machines.length; i += 1) {
    const a = left.machines[i];
    const b = right.machines[i];
    if (
      a === undefined ||
      b === undefined ||
      a.id !== b.id ||
      a.name !== b.name ||
      a.status !== b.status ||
      a.route !== b.route ||
      a.waiting !== b.waiting ||
      a.running !== b.running ||
      a.unread !== b.unread ||
      a.lastActivityMs !== b.lastActivityMs ||
      a.summarySeq !== b.summarySeq
    ) {
      return false;
    }
  }
  for (let i = 0; i < left.cards.length; i += 1) {
    const a = left.cards[i];
    const b = right.cards[i];
    if (
      a === undefined ||
      b === undefined ||
      a.environmentId !== b.environmentId ||
      a.threadId !== b.threadId ||
      a.projectId !== b.projectId ||
      a.title !== b.title ||
      a.status !== b.status ||
      a.updatedAtMs !== b.updatedAtMs ||
      a.preview !== b.preview
    ) {
      return false;
    }
  }
  for (let i = 0; i < left.pinnedBots.length; i += 1) {
    const a = left.pinnedBots[i];
    const b = right.pinnedBots[i];
    if (
      a === undefined ||
      b === undefined ||
      a.environmentId !== b.environmentId ||
      a.botId !== b.botId ||
      a.name !== b.name ||
      a.pinned !== b.pinned ||
      a.unreadCount !== b.unreadCount
    ) {
      return false;
    }
  }
  return (
    sameRecordValues(left.cursors, right.cursors) &&
    sameRecordValues(left.composerDrafts, right.composerDrafts)
  );
}
