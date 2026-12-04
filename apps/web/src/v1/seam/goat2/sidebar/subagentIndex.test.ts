import { describe, expect, it } from 'vitest';
import { openSubagent } from './subagentIndex.ts';
import type { Goat2SidebarCard } from './cardShell.ts';
import { threadKey } from '../../../../host/threadIdentity.ts';

const card = (id: string, parent: string | null) => ({ id, parent: parent ? { threadId: parent } : null, archivedAt: null } as Goat2SidebarCard);
describe('openSubagent', () => {
  const cards = { parent: card('parent', null), child: card('child', 'parent'), other: card('other', 'parent') };
  it('finds only the open child and its owner', () => {
    expect(openSubagent(cards, 'child')).toEqual({ ownerId: 'parent', child: cards.child });
    expect(openSubagent(cards, 'parent')).toBeNull();
    expect(openSubagent(cards, null)).toBeNull();
    expect(openSubagent({ child: cards.child }, 'child')).toBeNull();
  });
  it('resolves an open remote child to its own parent when ids collide', () => {
    const machine = { nodeId: 'peer', name: 'Peer' };
    const remoteChild = { ...card('child', 'parent'), machine };
    const remoteParent = { ...card('parent', null), machine };
    const remoteKey = threadKey('child', machine);
    const all = { ...cards, [remoteKey]: remoteChild, [threadKey('parent', machine)]: remoteParent };
    expect(openSubagent(all, remoteKey)).toEqual({ ownerId: threadKey('parent', machine), child: remoteChild });
    expect(openSubagent({ ...cards, [remoteKey]: remoteChild }, remoteKey)).toBeNull();
  });
});
