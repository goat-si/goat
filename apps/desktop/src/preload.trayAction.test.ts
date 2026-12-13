import { IPC_CHANNELS } from './ipcChannels.ts';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { it } from 'node:test';
import { runInNewContext } from 'node:vm';
import { preloadRequire } from "./testing/preloadRequire.ts";

it('validates tray actions, sends payloads and unsubscribes', () => {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const sends: unknown[][] = [];
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: 'a', branch: 'b', builtAt: null, dirty: false } }),
    send: (...args: unknown[]) => { sends.push(args); },
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => { listeners.set(name, fn); },
    removeListener: (name: string, fn: unknown) => { if (listeners.get(name) === fn) listeners.delete(name); },
  };
  const source = readFileSync(new URL('./preload.cts', import.meta.url), 'utf8');
  runInNewContext(stripTypeScriptTypes(source, { mode: 'strip' }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } },
      webFrame: { getZoomFactor: () => 1 },
      webUtils: {},
    })),
    process,
    Date,
  });
  const bridge = exposed.goat2Desktop as {
    onTrayAction: (listener: (a: unknown) => void) => () => void;
    setTrayMenu: (payload: unknown) => void;
    setUiStrings: (payload: unknown) => void;
  };
  const received: unknown[] = [];
  const off = bridge.onTrayAction((a: unknown) => received.push(JSON.stringify(a)));
  const emit = (value: unknown) => listeners.get('goat2:tray-action')?.({}, value);
  emit({ kind: 'inbox' });
  emit({ kind: 'new-thread' });
  emit({ kind: 'stop-all-computer-use' });
  emit({ kind: 'open-thread', threadId: 'one' });
  emit({ kind: 'open-bot', botId: 'main', threadId: 't-main' });
  // Invalid payloads are dropped
  emit({ kind: 'open-thread', threadId: '' });
  emit({ kind: 'open-bot', botId: '', threadId: 't-main' });
  emit({ kind: 'open-bot', botId: 'main', threadId: '' });
  emit({ kind: 'unknown' });
  emit(null);
  assert.deepEqual(received, [
    '{"kind":"inbox"}',
    '{"kind":"new-thread"}',
    '{"kind":"stop-all-computer-use"}',
    '{"kind":"open-thread","threadId":"one"}',
    '{"kind":"open-bot","botId":"main","threadId":"t-main"}',
  ]);
  off();
  emit({ kind: 'inbox' });
  assert.equal(received.length, 5);
  bridge.setTrayMenu({
    needsYou: 1,
    running: 0,
    recentThreads: [],
    computerUse: { threadCount: 1 },
    bots: [{ botId: 'main', threadId: 't-main', name: 'Main', role: 'main' }],
  });
  assert.equal(sends[0]?.[0], 'goat2:tray-menu');
  const strings = { locale: 'ko', strings: { file: '파일' } };
  bridge.setUiStrings(strings);
  assert.equal(sends[1]?.[0], IPC_CHANNELS.UI_STRINGS);
  assert.equal(sends[1]?.[1], strings);
});
