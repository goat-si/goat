import { it } from 'node:test';
import assert from 'node:assert/strict';
import { trayLabel, trayMenuTemplate } from './trayMenu.ts';

it('renders needs you, recent threads with overflow, and actions', () => {
  const calls: string[] = [];
  const threads = Array.from({ length: 7 }, (_, i) => ({ threadId: `${i}`, title: `Thread & ${i}`, project: 'Project' }));
  const items = trayMenuTemplate({ needsYou: 3, running: 2, recentThreads: threads }, {
    inbox: () => calls.push('inbox'),
    openThread: t => calls.push(t.threadId),
    openBot: b => calls.push(`bot:${b.botId}`),
    stopAllComputerUse: () => calls.push('stop-cu'),
    openApp: () => calls.push('open'),
    newThread: () => calls.push('new'),
    quit: () => calls.push('quit'),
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

it('renders Stop All Computer Use prominently when active and orders Main Bot before Pinned Bots', () => {
  const calls: string[] = [];
  const items = trayMenuTemplate({
    needsYou: 1,
    running: 2,
    recentThreads: [],
    computerUse: { threadCount: 2, appCount: 3 },
    bots: [
      { botId: 'ops', threadId: 't-ops', name: 'Ops & Alerts', role: 'member', pinned: true },
      { botId: 'main', threadId: 't-main', name: 'Main Bot', role: 'main' },
    ],
  }, {
    inbox: () => calls.push('inbox'),
    openThread: t => calls.push(t.threadId),
    openBot: b => calls.push(`bot:${b.botId}:${b.threadId}`),
    stopAllComputerUse: () => calls.push('stop-cu'),
    openApp: () => calls.push('open'),
    newThread: () => calls.push('new'),
    quit: () => calls.push('quit'),
  }, 'darwin');

  assert.equal(items[0]?.label, 'Stop All Computer Use');
  assert.equal(items[1]?.type, 'separator');
  assert.equal(items[2]?.label, 'Needs you 1');
  const botsHeaderIdx = items.findIndex(i => i.label === 'Bots');
  assert.ok(botsHeaderIdx > 2);
  assert.equal(items[botsHeaderIdx]?.enabled, false);
  // Main Bot comes first, followed by pinned Ops bot with escaped ampersand
  assert.equal(items[botsHeaderIdx + 1]?.label, 'Main Bot');
  assert.equal(items[botsHeaderIdx + 1]?.sublabel, 'Main bot');
  assert.equal(items[botsHeaderIdx + 2]?.label, 'Ops && Alerts');
  assert.equal(items[botsHeaderIdx + 2]?.sublabel, 'Pinned');

  items[0]?.click?.();
  items[botsHeaderIdx + 1]?.click?.();
  items[botsHeaderIdx + 2]?.click?.();
  assert.deepEqual(calls, ['stop-cu', 'bot:main:t-main', 'bot:ops:t-ops']);

  // Zero active computer-use threads hides Stop All Computer Use
  const idleItems = trayMenuTemplate({
    needsYou: 0,
    running: 0,
    recentThreads: [],
    computerUse: { threadCount: 0 },
  }, {
    inbox: () => undefined,
    openThread: () => undefined,
    openBot: () => undefined,
    stopAllComputerUse: () => undefined,
    openApp: () => undefined,
    newThread: () => undefined,
    quit: () => undefined,
  }, 'linux');
  assert.equal(idleItems.some(i => i.label === 'Stop All Computer Use'), false);
});

it('normalizes labels without splitting unicode', () => {
  assert.equal(trayLabel('   '), 'Untitled thread');
  assert.equal(trayLabel('😀😀😀', 2), '😀…');
});
