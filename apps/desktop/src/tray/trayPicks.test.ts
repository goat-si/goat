// Adapted from apps/desktop/src/tray/trayPicks.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { createTrayPicks, dispatchTrayAction } from './trayPicks.ts';
import type { TrayAction } from './trayMenuPayload.ts';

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

it('dispatches stop-all-computer-use without activating the window or queuing replay, while navigational actions activate and pick', () => {
  const received: TrayAction[] = [];
  let activates = 0;
  const activateWindow = () => { activates++; };
  const renderer = {
    isDestroyed: () => false,
    send: (_channel: string, action: TrayAction) => { received.push(action); },
  };
  const picks = createTrayPicks<TrayAction, typeof renderer>('action');

  // When no renderer is listening, stop-all-computer-use must NOT activate the window and must NOT queue for later replay.
  dispatchTrayAction({ kind: 'stop-all-computer-use' }, picks, activateWindow);
  assert.equal(activates, 0);
  picks.listening(renderer);
  assert.deepEqual(received, []);

  // When a renderer is listening, stop-all-computer-use delivers immediately without stealing focus.
  dispatchTrayAction({ kind: 'stop-all-computer-use' }, picks, activateWindow);
  assert.equal(activates, 0);
  assert.deepEqual(received, [{ kind: 'stop-all-computer-use' }]);

  // Navigational actions activate the window and pick (delivering or queuing as usual).
  const navActions: TrayAction[] = [
    { kind: 'inbox' },
    { kind: 'open-thread', threadId: 't-1' },
    { kind: 'open-bot', botId: 'ops', threadId: 't-ops' },
    { kind: 'new-thread' },
  ];
  for (const action of navActions) {
    dispatchTrayAction(action, picks, activateWindow);
  }
  assert.equal(activates, navActions.length);
  assert.deepEqual(received, [{ kind: 'stop-all-computer-use' }, ...navActions]);
});

it('invokes fallback for stop-all-computer-use when no renderer window is open or the window is destroyed, without activating a window', () => {
  const received: TrayAction[] = [];
  const fallbacks: TrayAction[] = [];
  let activates = 0;
  let destroyed = false;
  const activateWindow = () => { activates++; };
  const renderer = {
    isDestroyed: () => destroyed,
    send: (_channel: string, action: TrayAction) => { received.push(action); },
  };
  const picks = createTrayPicks<TrayAction, typeof renderer>('action');

  // No window open yet -> fallback fires directly, window is NOT activated.
  const stop = () => dispatchTrayAction(
    { kind: 'stop-all-computer-use' }, picks, activateWindow, (action) => fallbacks.push(action),
  );
  assert.equal(stop(), true);
  assert.equal(activates, 0);
  assert.deepEqual(fallbacks, [{ kind: 'stop-all-computer-use' }]);

  // Register a renderer, then destroy it (simulating closed main BrowserWindow) -> fallback fires again.
  picks.listening(renderer);
  assert.deepEqual(received, []);
  destroyed = true;
  assert.equal(stop(), true);
  assert.equal(activates, 0);
  assert.deepEqual(received, []);
  assert.deepEqual(fallbacks, [
    { kind: 'stop-all-computer-use' },
    { kind: 'stop-all-computer-use' },
  ]);
});
