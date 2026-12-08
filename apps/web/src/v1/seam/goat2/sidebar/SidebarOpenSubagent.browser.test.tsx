import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { HostProvider } from '../../../../host/HostProvider';
import { HostClient } from '../../../../host/client';
import { memoryStorage } from '../../../../host/outbox';
import { demoWorld } from '../../../../host/demoWorld';
import { blankCard, FakeHost } from '../../../../host/fakeHost';
import { ThreadMode } from '../../../../threads/ThreadMode';
import { DEFAULT_UI } from '../../../../ui-state/uiState';
import type { Transport } from '../../../../host/transport';
import { formatRelativeTimeLabel } from '../../../timestampFormat';

it('shows only the open child below its owner and sends a run-fenced stop', async () => {
  await page.viewport(1440, 900);
  const world = demoWorld();
  const parent = world.threads['t-billing']!;
  for (const [id, thread] of Object.entries(world.threads)) if (thread.card.parent?.threadId === parent.card.id) delete world.threads[id];
  const card = blankCard('sidebar-child', 'worker', 'Sidebar child', parent.card.updatedAt, { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: 'item' }, model: 'test', cwd: '/demo' });
  world.threads[card.id] = { card: { ...card, status: 'running', activeRunId: 'child-run' }, lines: [] };
  const idle = blankCard('sidebar-idle', 'worker', 'Idle child', parent.card.updatedAt, { botId: 'reviewer', parent: { threadId: parent.card.id, byItemId: 'item-idle' }, model: 'test', cwd: '/demo' });
  world.threads[idle.id] = { card: idle, lines: [] };
  const fake = new FakeHost(world);
  const frames: unknown[] = [];
  const transport: Transport = { get state() { return fake.state }, send: frame => { frames.push(frame); fake.send(frame) }, close: () => fake.close(), onState: cb => fake.onState(cb), onFrame: cb => fake.onFrame(cb) };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: 'integration' });
  const host = document.createElement('div'); host.style.cssText = 'width:1200px;height:800px'; document.body.append(host);
  const root = createRoot(host);
  const render = (id: string) => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: 'threads', threadId: id }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  try {
    render(card.id);
    await vi.waitFor(() => expect(host.querySelector('[aria-label="Open subagent"]')).not.toBeNull());
    const row = host.querySelector<HTMLElement>('[aria-label="Open subagent"]')!;
    expect(row.textContent).toContain('Sidebar child');
    expect(row.textContent).toContain('running');
    expect(host.querySelector('[aria-label="Idle child, idle"]')).toBeNull();
    expect(row.closest('li')?.textContent).toContain(parent.card.title);
    await page.screenshot({ element: host, path: '../../../../../../.vitest/sidebar-open-child.png' });
    row.querySelector<HTMLButtonElement>('[aria-label="Stop task Sidebar child"]')!.click();
    await vi.waitFor(() => expect(frames).toContainEqual(expect.objectContaining({ type: 'stop_agents', threadId: parent.card.id, targets: [{ kind: 'thread', threadId: card.id, expectedRunId: 'child-run' }] })));
    render(parent.card.id);
    await vi.waitFor(() => expect(host.querySelector('[aria-label="Open subagent"]')).toBeNull());
    render(idle.id);
    await vi.waitFor(() => expect(host.querySelector<HTMLButtonElement>('[aria-label="Stop task Idle child"]')?.disabled).toBe(true));
    // The disabled stop explains itself through the app tooltip's focusable, labelled trigger (no native title).
    const noRun = host.querySelector<HTMLElement>('[aria-label="No active run to stop"]');
    expect(noRun?.tabIndex).toBe(0);
    expect(noRun?.querySelector('[aria-label="Stop task Idle child"]')).not.toBeNull();
    // v1 wording from the shared delegated-child state: a finished child shows when it last changed, never the raw
    // card status word ("idle").
    const idleRow = host.querySelector('[aria-label="Open subagent"]')!;
    expect(idleRow.querySelector('[aria-current="page"]')?.getAttribute('aria-label')).toBe(`Idle child, ${formatRelativeTimeLabel(idle.updatedAt)}`);
  } finally { root.unmount(); client.close(); host.remove(); }
});
