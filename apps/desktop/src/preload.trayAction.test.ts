// Adapted from apps/desktop/src/preload.trayAction.test.ts:1-67 @ 916b5ccc1b2.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { it } from 'node:test';
import { runInNewContext } from 'node:vm';

it('validates tray actions, sends payloads and unsubscribes', () => {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, any> = {};
  const sends: unknown[][] = [];
  const ipcRenderer = {sendSync: () => ({wsUrl:null, token:null, build:{commit:'a', branch:'b', builtAt:null, dirty:false}}),
    send: (...args: unknown[]) => {sends.push(args);}, on: (name: string, fn: (event: unknown, payload: unknown) => void) => {listeners.set(name, fn);},
    removeListener: (name: string, fn: unknown) => {if (listeners.get(name) === fn) listeners.delete(name);}};
  const source = readFileSync(new URL('./preload.cts', import.meta.url), 'utf8');
  runInNewContext(stripTypeScriptTypes(source, {mode:'strip'}), {require: () => ({ipcRenderer, contextBridge:{exposeInMainWorld: (name: string, value: unknown) => {exposed[name] = value;}}, webUtils:{}}), process});
  const bridge = exposed.goat2Desktop;
  const received: unknown[] = [];
  const off = bridge.onTrayAction((a: unknown) => received.push(JSON.stringify(a)));
  const emit = (value: unknown) => listeners.get('goat2:tray-action')?.({}, value);
  emit({kind:'inbox'}); emit({kind:'new-thread'}); emit({kind:'open-thread', threadId:'one'});
  emit({kind:'open-thread', threadId:''}); emit({kind:'unknown'}); emit(null);
  assert.deepEqual(received, ['{"kind":"inbox"}', '{"kind":"new-thread"}', '{"kind":"open-thread","threadId":"one"}']);
  off(); emit({kind:'inbox'});
  assert.equal(received.length, 3);
  bridge.setTrayMenu({needsYou:1, running:0, recentThreads:[]});
  assert.equal(sends[0]?.[0], 'goat2:tray-menu');
});
