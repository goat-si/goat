// Adapted from v1 sidebar/subagentIndex.ts @ 916b5ccc1b2: only the open child needs an owner lookup.
import type { Goat2SidebarCard } from './cardShell.ts';
import { threadKey } from '../../../../host/threadIdentity.ts';

export function openSubagent(cards: Readonly<Record<string, Goat2SidebarCard>>, activeId: string | null) {
  const child = activeId ? cards[activeId] : undefined;
  if (!child?.parent || child.archivedAt) return null;
  const ownerId = threadKey(child.parent.threadId, child.machine);
  if (!cards[ownerId]) return null;
  return { ownerId, child };
}
