import { it } from 'node:test';
import assert from 'node:assert/strict';
import { parseTrayMenuPayload } from './trayMenuPayload.ts';

it('accepts a valid payload and rejects malformed or oversized input', () => {
  const valid = { needsYou: 2, running: 1, recentThreads: [{ threadId: 'a', title: 'A', project: null }] };
  assert.deepEqual(parseTrayMenuPayload(valid), valid);

  const extended = {
    ...valid,
    computerUse: { threadCount: 2, appCount: 3, statusText: 'Use tray Stop on Windows' },
    bots: [
      { botId: 'main', threadId: 't-main', name: 'Main', role: 'main' as const },
      { botId: 'ops', threadId: 't-ops', name: 'Ops Bot', role: 'member' as const, pinned: true },
    ],
  };
  assert.deepEqual(parseTrayMenuPayload(extended), extended);
  assert.deepEqual(parseTrayMenuPayload({ ...valid, computerUse: null }), { ...valid, computerUse: null });
  const fiveBots = Array.from({ length: 5 }, (_, i) => ({
    botId: `b${i}`,
    threadId: `t${i}`,
    name: `Bot ${i}`,
    role: (i === 0 ? 'main' : 'member') as 'main' | 'member',
  }));
  assert.deepEqual(parseTrayMenuPayload({ ...valid, bots: fiveBots }), { ...valid, bots: fiveBots });
  const eightBots = Array.from({ length: 8 }, (_, i) => ({
    botId: `b${i}`,
    threadId: `t${i}`,
    name: `Bot ${i}`,
    role: (i === 0 ? 'main' : 'member') as 'main' | 'member',
  }));
  assert.deepEqual(parseTrayMenuPayload({ ...valid, bots: eightBots }), {
    ...valid,
    bots: eightBots.slice(0, 5),
  });

  const withHubMeta = {
    needsYou: 1,
    running: 1,
    recentThreads: [
      { threadId: 't1', title: 'Running', project: 'GOAT 2', status: 'running' as const, machine: 'Mac Studio' },
    ],
  };
  assert.deepEqual(parseTrayMenuPayload(withHubMeta), withHubMeta);

  for (const input of [
    null,
    {},
    [],
    { ...valid, running: -1 },
    { ...valid, needsYou: NaN },
    { ...valid, recentThreads: Array(21).fill(valid.recentThreads[0]) },
    { ...valid, recentThreads: [{ threadId: '', title: 'a', project: null }] },
    { ...valid, recentThreads: [{ threadId: 'a', title: 'a', project: 3 }] },
    { ...valid, recentThreads: [{ threadId: 'a', title: 'a', project: null, status: 'bogus' }] },
    { ...valid, recentThreads: [{ threadId: 'a', title: 'a', project: null, machine: 123 }] },
    { ...valid, computerUse: 'bad' },
    { ...valid, computerUse: { threadCount: -1 } },
    { ...valid, computerUse: { threadCount: 1, appCount: 1.5 } },
    { ...valid, computerUse: { threadCount: 1, statusText: 123 } },
    { ...valid, computerUse: { threadCount: 1, statusText: 'x'.repeat(201) } },
    { ...valid, bots: 'not-array' },
    { ...valid, bots: [{ botId: '', threadId: 't', name: 'Bot', role: 'main' }] },
    { ...valid, bots: [{ botId: 'b', threadId: '', name: 'Bot', role: 'main' }] },
    { ...valid, bots: [{ botId: 'b', threadId: 't', name: 'Bot', role: 'admin' }] },
    { ...valid, bots: [{ botId: 'b', threadId: 't', name: 'Bot', role: 'member', pinned: 'yes' }] },
    { ...valid, poolNotice: 3 },
    { ...valid, poolNotice: 'x'.repeat(201) },
    { ...valid, bots: [{ botId: 'goat', threadId: 't-main', name: 'GOAT', role: 'main', machine: 7 }] },
    { ...valid, bots: [{ botId: 'goat', threadId: 't-main', name: 'GOAT', role: 'main', machine: 'm'.repeat(201) }] },
  ]) {
    assert.equal(parseTrayMenuPayload(input), null);
  }

  const pool = {
    needsYou: 0,
    running: 0,
    recentThreads: [],
    bots: [{ botId: 'goat', threadId: 't-main', name: 'GOAT', role: 'main' as const, machine: 'mac-studio' }],
    poolNotice: 'home-mac asleep · mac-studio answers',
  };
  assert.deepEqual(parseTrayMenuPayload(pool), pool);
  assert.deepEqual(
    parseTrayMenuPayload({ ...pool, bots: [{ ...pool.bots[0], machine: ' studio\u0007 ' }], poolNotice: ' line\n ' }),
    { ...pool, bots: [{ ...pool.bots[0], machine: 'studio' }], poolNotice: 'line' },
  );
});
