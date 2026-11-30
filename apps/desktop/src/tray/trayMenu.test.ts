// Adapted from apps/desktop/src/tray/trayMenu.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { trayLabel, trayMenuTemplate } from './trayMenu.ts';

it('renders needs you, recent threads with overflow, and actions', () => {
  const calls: string[] = [];
  const threads = Array.from({length: 7}, (_, i) => ({threadId: `${i}`, title: `Thread & ${i}`, project: 'Project'}));
  const items = trayMenuTemplate({needsYou: 3, running: 2, recentThreads: threads}, {
    inbox: () => calls.push('inbox'), openThread: t => calls.push(t.threadId),
    openApp: () => calls.push('open'), newThread: () => calls.push('new'), quit: () => calls.push('quit'),
  }, 'darwin');
  assert.equal(items[0]?.label, 'Needs you 3');
  items[0]?.click?.();
  assert.equal(items[3]?.label, 'Thread && 0');
  assert.equal(items[3]?.sublabel, 'Project');
  const more = items.find(i => i.label === 'More');
  assert.equal(more?.submenu?.length, 2);
  more?.submenu?.[1]?.click?.();
  for (const label of ['Open', 'New Thread', 'Quit']) items.find(i => i.label === label)?.click?.();
  assert.deepEqual(calls, ['inbox', '6', 'open', 'new', 'quit']);
});
it('normalizes labels without splitting unicode', () => {
  assert.equal(trayLabel('   '), 'Untitled thread');
  assert.equal(trayLabel('😀😀😀', 2), '😀…');
});
