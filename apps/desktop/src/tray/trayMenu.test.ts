import { readFileSync } from 'node:fs';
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

  assert.equal(items[0]?.label, 'Stop all computer use (2)');
  assert.equal(items.some(i => i.label?.includes('■')), false);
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

  // Zero active computer-use threads hides Stop all computer use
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
  assert.equal(idleItems.some(i => i.label?.includes('Stop all computer use')), false);
});

it('caps rendered tray bots at 5', () => {
  const bots = Array.from({ length: 7 }, (_, i) => ({
    botId: `bot-${i}`,
    threadId: `t-${i}`,
    name: `Bot ${i}`,
    role: (i === 6 ? 'main' : 'member') as 'main' | 'member',
    ...(i < 6 ? { pinned: true } : {}),
  }));
  const items = trayMenuTemplate({
    needsYou: 0,
    running: 0,
    recentThreads: [],
    bots,
  }, {
    inbox: () => undefined,
    openThread: () => undefined,
    openBot: () => undefined,
    stopAllComputerUse: () => undefined,
    openApp: () => undefined,
    newThread: () => undefined,
    quit: () => undefined,
  }, 'darwin');
  const botsHeaderIdx = items.findIndex(i => i.label === 'Bots');
  const separatorAfterBots = items.findIndex((i, idx) => idx > botsHeaderIdx && i.type === 'separator');
  const renderedBots = items.slice(botsHeaderIdx + 1, separatorAfterBots);
  assert.equal(renderedBots.length, 5);
  assert.equal(renderedBots[0]?.label, 'Bot 6');
});

it('normalizes labels without splitting unicode', () => {
  assert.equal(trayLabel('   '), 'Untitled thread');
  assert.equal(trayLabel('😀😀😀', 2), '😀…');
});

it('renders Running threads hub section before Recent threads with project and machine sublabel', () => {
  const calls: string[] = [];
  const items = trayMenuTemplate(
    {
      needsYou: 0,
      running: 1,
      recentThreads: [
        { threadId: 't-run', title: 'Deploy', project: 'GOAT 2', status: 'running', machine: 'Mac Studio' },
        { threadId: 't-idle', title: 'Review', project: 'Docs', status: 'idle' },
      ],
    },
    {
      inbox: () => calls.push('inbox'),
      openThread: (t) => calls.push(t.threadId),
      openBot: () => undefined,
      stopAllComputerUse: () => undefined,
      openApp: () => undefined,
      newThread: () => undefined,
      quit: () => undefined,
    },
    'darwin',
  );
  const runningHeaderIdx = items.findIndex((i) => i.label === 'Running threads');
  const recentHeaderIdx = items.findIndex((i) => i.label === 'Recent threads');
  assert.ok(runningHeaderIdx >= 0);
  assert.ok(recentHeaderIdx > runningHeaderIdx);
  assert.equal(items[runningHeaderIdx + 1]?.label, 'Deploy');
  assert.equal(items[runningHeaderIdx + 1]?.sublabel, 'GOAT 2 · Mac Studio');
  assert.equal(items[recentHeaderIdx + 1]?.label, 'Review');
  assert.equal(items[recentHeaderIdx + 1]?.sublabel, 'Docs');
  items[runningHeaderIdx + 1]?.click?.();
  assert.deepEqual(calls, ['t-run']);
});

it('contains no banned raw stop glyph in trayMenu.ts', () => {
  const source = readFileSync(new URL('./trayMenu.ts', import.meta.url), 'utf8');
  assert.equal(source.includes('■'), false);
});

it('uses fallback title before project/machine suffix and preserves metadata when truncating on win32/linux', () => {
  const noop = {
    inbox: () => undefined,
    openThread: () => undefined,
    openBot: () => undefined,
    stopAllComputerUse: () => undefined,
    openApp: () => undefined,
    newThread: () => undefined,
    quit: () => undefined,
  };
  for (const platform of ['win32', 'linux'] as const) {
    const items = trayMenuTemplate(
      {
        needsYou: 0,
        running: 0,
        recentThreads: [
          { threadId: 't-empty', title: '   ', project: 'GOAT 2' },
          {
            threadId: 't-long',
            title: 'Investigate Wayland fractional scaling titlebar issue',
            project: 'goat',
            machine: 'linux-box',
          },
        ],
        bots: [{ botId: 'b-empty', threadId: 't-bot', name: '  \u0007\u202e ', role: 'main', machine: 'mac-studio' }],
      },
      noop,
      platform,
    );
    const botRow = items.find((i) => i.label?.includes('mac-studio'));
    assert.equal(botRow?.label, 'Untitled bot · mac-studio');
    const emptyThread = items.find((i) => i.label?.includes('GOAT 2'));
    assert.equal(emptyThread?.label, 'Untitled thread · GOAT 2');
    const longThread = items.find((i) => i.label?.includes('goat · linux-box'));
    assert.ok(longThread?.label, `platform=${platform} must preserve project/machine suffix on long thread title`);
    assert.ok(longThread.label.includes('… · goat · linux-box'), `unexpected truncated label: ${longThread.label}`);
  }
  assert.equal(trayLabel('Safe\u0007\u202eTitle'), 'Safe Title');
});
