// Port of apps/desktop/src/tray/trayMenuGate.test.ts:1-50 @ 916b5ccc1b2.
import assert from 'node:assert/strict';
import { it } from 'node:test';
import { createTrayMenuGate, menuUpdatesWhileOpen } from './trayMenuGate.ts';

it('defers updates while open and applies only the latest once', () => {
  const applied: string[] = [];
  const gate = createTrayMenuGate('A', (menu) => applied.push(menu), false);
  gate.opened();
  gate.update('B');
  gate.update('C');
  assert.deepEqual(applied, []);
  gate.closed();
  gate.update('C');
  assert.deepEqual(applied, ['C']);
  gate.reapply();
  assert.deepEqual(applied, ['C', 'C']);
});

it('applies the initial menu and updates live on Linux', () => {
  const applied: string[] = [];
  const gate = createTrayMenuGate('A', (menu) => applied.push(menu), menuUpdatesWhileOpen('linux'));
  gate.reapply();
  gate.opened();
  gate.update('B');
  assert.deepEqual(applied, ['A', 'B']);
  assert.equal(menuUpdatesWhileOpen('darwin'), false);
  assert.equal(menuUpdatesWhileOpen('win32'), false);
});
