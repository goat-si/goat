// Adapted from apps/desktop/src/tray/DesktopTray.ts:115-160 @ 916b5ccc1b2.
import assert from 'node:assert/strict';
import { it } from 'node:test';
import { installDesktopTray, type MenuPort } from './DesktopTray.ts';
import type { MenuItemConstructorOptions, NativeImage } from 'electron';

it('builds gated menus, routes picks and updates the tooltip independently', () => {
  const menus: {items: MenuItemConstructorOptions[]; events: Record<string, () => void>}[] = [];
  const calls: string[] = [], tips: string[] = [];
  let destroyed = false, template = false, click = () => {};
  const image = {addRepresentation: () => {}, setTemplateImage: (v: boolean) => {template = v;}} as unknown as NativeImage;
  const tray = installDesktopTray({platform:'darwin', appName:'GOAT 2 (Dev)', createImage: () => image,
    createTray: () => ({setContextMenu: () => {}, setToolTip: tip => tips.push(tip), on: (_e, fn) => {click = fn;}, destroy: () => {destroyed = true;}}),
    buildMenu: items => { const entry = {items, events: {} as Record<string, () => void>}; menus.push(entry); return {on: (name, fn) => {entry.events[name] = fn;}} as MenuPort; },
    actions: {inbox: () => calls.push('inbox'), openThread: t => calls.push(t.threadId), openApp: () => calls.push('open'), newThread: () => calls.push('new'), quit: () => calls.push('quit')},
  });
  assert.equal(template, true);
  assert.equal(menus.length, 1);
  menus[0]!.events['menu-will-show']!();
  tray.update({needsYou: 2, running: 3, recentThreads:[{threadId:'a', title:'A', project:null}]});
  assert.equal(menus.length, 1);
  assert.equal(tips.at(-1), 'GOAT 2 (Dev) · 3 running');
  menus[0]!.events['menu-will-close']!();
  assert.equal(menus.length, 2);
  const items = menus[1]!.items;
  for (const label of ['Needs you 2', 'A', 'New Thread', 'Quit']) {
    const item = items.find(i => i.label === label)!;
    (item.click as () => void)();
  }
  click();
  assert.deepEqual(calls, ['inbox','a','new','quit','open']);
  tray.destroy();
  assert.equal(destroyed, true);
});
