// W2-Pool Step 3: the tray's row for the Pool's main bot on another desktop says where it runs, the failover line shows
// under Bots, and a payload without either is read and drawn exactly as before.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { parseTrayMenuPayload } from './trayMenuPayload.ts';
import { trayMenuTemplate, type TrayMenuActions } from './trayMenu.ts';

const base = { needsYou: 0, running: 0, recentThreads: [] };
const actions = (calls: string[]): TrayMenuActions => ({
  inbox: () => calls.push('inbox'),
  openThread: (t) => calls.push(t.threadId),
  openBot: (b) => calls.push('bot:' + b.botId + ':' + b.threadId),
  stopAllComputerUse: () => calls.push('stop'),
  openApp: () => calls.push('open'),
  newThread: () => calls.push('new'),
  quit: () => calls.push('quit'),
});

it('reads the Pool main machine and the failover line and refuses bad ones', () => {
  const pool = {
    ...base,
    bots: [{ botId: 'goat', threadId: 't-main', name: 'GOAT', role: 'main' as const, machine: 'mac-studio' }],
    poolNotice: 'home-mac asleep · mac-studio answers',
  };
  assert.deepEqual(parseTrayMenuPayload(pool), pool);
  assert.deepEqual(
    parseTrayMenuPayload({ ...base, bots: [{ ...pool.bots[0], machine: ' studio\u0007 ' }], poolNotice: ' line\n ' }),
    { ...base, bots: [{ ...pool.bots[0], machine: 'studio' }], poolNotice: 'line' },
  );
  for (const bad of [
    { ...base, poolNotice: 3 },
    { ...base, poolNotice: 'x'.repeat(201) },
    { ...base, bots: [{ ...pool.bots[0], machine: 7 }] },
    { ...base, bots: [{ ...pool.bots[0], machine: 'm'.repeat(201) }] },
  ]) {
    assert.equal(parseTrayMenuPayload(bad), null, JSON.stringify(bad).slice(0, 80));
  }
});

it('names the machine of a remote main bot and opens it as the main bot', () => {
  const calls: string[] = [];
  const menu = {
    ...base,
    bots: [{ botId: 'goat', threadId: 'm-studio::t-main', name: 'GOAT', role: 'main' as const, machine: 'mac-studio' }],
    poolNotice: 'home-mac asleep · mac-studio answers',
  };
  const mac = trayMenuTemplate(menu, actions(calls), 'darwin');
  const header = mac.findIndex((i) => i.label === 'Bots');
  assert.equal(mac[header + 1]?.label, 'home-mac asleep · mac-studio answers');
  assert.equal(mac[header + 1]?.enabled, false);
  assert.equal(mac[header + 2]?.label, 'GOAT');
  assert.equal(mac[header + 2]?.sublabel, 'Main bot · mac-studio');
  mac[header + 2]?.click?.();
  assert.deepEqual(calls, ['bot:goat:m-studio::t-main']);
  const linux = trayMenuTemplate(menu, actions([]), 'linux');
  assert.ok(linux.some((i) => i.label === 'GOAT · mac-studio'));
});

it('a failover line shows under Bots even with no bot rows', () => {
  const items = trayMenuTemplate({ ...base, poolNotice: 'home-mac asleep · main bot waits' }, actions([]), 'darwin');
  const header = items.findIndex((i) => i.label === 'Bots');
  assert.ok(header > 0);
  assert.equal(items[header + 1]?.label, 'home-mac asleep · main bot waits');
});

it('Pool off: a payload without machine or poolNotice draws the menu as before', () => {
  const menu = { ...base, bots: [{ botId: 'goat', threadId: 't-main', name: 'GOAT', role: 'main' as const }] };
  assert.deepEqual(parseTrayMenuPayload(menu), menu);
  const items = trayMenuTemplate(menu, actions([]), 'darwin');
  const header = items.findIndex((i) => i.label === 'Bots');
  assert.equal(items[header + 1]?.label, 'GOAT');
  assert.equal(items[header + 1]?.sublabel, 'Main bot');
  assert.equal(items.filter((i) => i.enabled === false).length, 1, 'only the Bots header is disabled');
  assert.equal(trayMenuTemplate(base, actions([]), 'darwin').some((i) => i.label === 'Bots'), false);
});
