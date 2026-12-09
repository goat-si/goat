// @vitest-environment jsdom
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { blankCard } from '../../../../host/fakeHost.ts';
import { threadKey } from '../../../../host/threadIdentity.ts';
import { cardShell } from './cardShell.ts';
import type { ThreadCard } from '@goat2/contracts-rs';

const mocks = vi.hoisted(() => ({ state: { state: { cards: {} as Record<string, ThreadCard> } }, stop: vi.fn() }));
vi.mock('../../../../host/HostProvider.tsx', () => ({ useClient: () => ({}), useOptionalHostClient: () => null, useHostSelector: (fn: (state: typeof mocks.state) => unknown) => fn(mocks.state) }));
vi.mock('../../../../agents/stopAgents.ts', () => ({ createStopAgentsPort: (_client: unknown, owner: string) => (requests: unknown) => mocks.stop(owner, requests) }));
import { SidebarOpenSubagent } from '../../components/sidebar/SidebarOpenSubagent.tsx';

it('uses the remote child and owner when local ids collide', async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  const machine = { nodeId: 'peer', name: 'Peer' };
  const parent = { threadId: 'owner', byItemId: 'item' };
  const local = { ...blankCard('child', 'worker', 'Local', '2026-01-01', { parent, botId: 'worker', model: 'test', cwd: '/demo' }), status: 'idle' as const };
  const remote = { ...local, title: 'Remote', machine, status: 'running' as const, activeRunId: 'remote-run' };
  const cards = { child: local, [threadKey('child', machine)]: remote };
  mocks.state = { state: { cards } };
  mocks.stop.mockResolvedValue([{ status: 'stopped' }]);
  const shell = cardShell(remote, cards)!;
  const container = document.createElement('div');
  const root = createRoot(container);
  try {
    await act(async () => root.render(<SidebarOpenSubagent thread={shell} onOpen={() => {}} />));
    expect(container.textContent).toContain('running');
    const button = container.querySelector<HTMLButtonElement>('[aria-label="Stop task Remote"]')!;
    expect(button.disabled).toBe(false);
    await act(async () => button.click());
    expect(mocks.stop).toHaveBeenCalledWith(threadKey('owner', machine), [{ key: threadKey('child', machine), target: { kind: 'thread', threadId: 'child', expectedRunId: 'remote-run' } }]);
  } finally { act(() => root.unmount()); }
});
