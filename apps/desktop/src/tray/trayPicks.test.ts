// Adapted from apps/desktop/src/tray/trayPicks.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { createTrayPicks } from './trayPicks.ts';
it('retains latest pick until a live renderer listens and does not replay sends', () => {
  const calls: string[] = [];
  const renderer = {isDestroyed: () => false, send: (channel: string, action: string) => calls.push(`${channel}:${action}`)};
  const picks = createTrayPicks<string, typeof renderer>('action');
  picks.pick('old'); picks.pick('new'); picks.send('discard');
  picks.listening(renderer);
  assert.deepEqual(calls, ['action:new']);
  assert.equal(picks.isListening(renderer), true);
  picks.pick('now');
  assert.equal(picks.gone(renderer), true);
  picks.send('discard');
  assert.deepEqual(calls, ['action:new', 'action:now']);
});

it('holds picks across destroyed renderers and ignores an unrelated gone event', () => {
  let destroyed = true;
  const received: string[] = [];
  const renderer = {isDestroyed: () => destroyed, send: (_channel: string, action: string) => { received.push(action); }};
  const other = {isDestroyed: () => false, send: (_channel: string, _action: string) => {}};
  const picks = createTrayPicks<string, typeof renderer>('action');
  picks.listening(renderer);
  picks.pick('waiting');
  assert.deepEqual(received, []);
  assert.equal(picks.gone(other), false);
  destroyed = false;
  picks.listening(renderer);
  assert.deepEqual(received, ['waiting']);
});
