// Adapted from apps/desktop/src/tray/trayResidency.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { closeOutcome, statusNotifierHostAvailable, type CloseContext, type WatcherBus } from './trayResidency.ts';
it('only hides or probes when the icon can restore the window', () => {
  const context: CloseContext = {platform:'win32', iconShown:true, quitting:false, sessionEnding:false};
  assert.equal(closeOutcome(context), 'hide');
  assert.equal(closeOutcome({...context, platform:'linux'}), 'probe');
  assert.equal(closeOutcome({...context, platform:'darwin'}), 'close');
  assert.equal(closeOutcome({...context, quitting:true}), 'close');
  assert.equal(closeOutcome({...context, sessionEnding:true}), 'close');
  assert.equal(closeOutcome({...context, iconShown:false}), 'close');
});
it('checks the panel and disconnects, including timeout and late connection', async () => {
  let disconnected = 0;
  const bus: WatcherBus = {onError: () => {}, hostRegistered: async () => true, disconnect: () => { disconnected++; }};
  assert.equal(await statusNotifierHostAvailable(async () => bus), true);
  assert.equal(disconnected, 1);
  let connect!: (bus: WatcherBus) => void;
  assert.equal(await statusNotifierHostAvailable(() => new Promise(resolve => {connect = resolve;}), 5), false);
  connect(bus);
  await Promise.resolve();
  assert.equal(disconnected, 2);
});

it('hides Windows and allows a later quit; Linux closes when no host is available', async () => {
  const { attachCloseToTray } = await import('./trayResidency.ts');
  let listener: (event: {preventDefault(): void}) => void = () => {};
  let hidden = 0, closed = 0, quitting = false;
  const window = {on: (_event: 'close', fn: typeof listener) => {listener = fn;}, isDestroyed: () => false,
    hide: () => {hidden++;}, close: () => {let prevented = false; listener({preventDefault: () => {prevented = true;}}); if (!prevented) closed++;}};
  attachCloseToTray(window, {context: () => ({platform:'win32', iconShown:true, quitting, sessionEnding:false}), hostAvailable: async () => true});
  window.close();
  assert.equal(hidden, 1);
  quitting = true;
  window.close();
  assert.equal(closed, 1);
  attachCloseToTray(window, {context: () => ({platform:'linux', iconShown:true, quitting:false, sessionEnding:false}), hostAvailable: async () => false});
  window.close();
  await Promise.resolve();
  assert.equal(closed, 2);
});

it('treats bus errors, rejected probes and non-boolean answers as unavailable', async () => {
  let disconnects = 0;
  const bus = (value: unknown): WatcherBus => ({onError: () => {}, hostRegistered: async () => value, disconnect: () => {disconnects++;}});
  assert.equal(await statusNotifierHostAvailable(async () => bus('true')), false);
  assert.equal(await statusNotifierHostAvailable(async () => {throw new Error('no bus');}), false);
  assert.equal(await statusNotifierHostAvailable(async () => ({...bus(false), hostRegistered: async () => {throw new Error('no service');}})), false);
  assert.equal(disconnects, 2);
});
