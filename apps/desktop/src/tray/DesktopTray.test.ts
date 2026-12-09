import assert from 'node:assert/strict';
import { it } from 'node:test';
import { installDesktopTray, trayToolTip, type MenuPort } from './DesktopTray.ts';
import type { MenuItemConstructorOptions, NativeImage } from 'electron';

it('builds gated menus, routes picks and updates the tooltip independently', () => {
  const menus: { items: MenuItemConstructorOptions[]; events: Record<string, () => void> }[] = [];
  const calls: string[] = [], tips: string[] = [];
  let destroyed = false, template = false, click = () => {};
  const image = { addRepresentation: () => {}, setTemplateImage: (v: boolean) => { template = v; } } as unknown as NativeImage;
  const tray = installDesktopTray({
    platform: 'darwin',
    appName: 'GOAT 2 (Dev)',
    createImage: () => image,
    createTray: () => ({
      setContextMenu: () => {},
      setToolTip: tip => tips.push(tip),
      on: (_e, fn) => { click = fn; },
      destroy: () => { destroyed = true; },
    }),
    buildMenu: items => {
      const entry = { items, events: {} as Record<string, () => void> };
      menus.push(entry);
      return { on: (name, fn) => { entry.events[name] = fn; } } as MenuPort;
    },
    actions: {
      inbox: () => calls.push('inbox'),
      openThread: t => calls.push(t.threadId),
      openBot: b => calls.push(`bot:${b.botId}`),
      stopAllComputerUse: () => calls.push('stop-cu'),
      openApp: () => calls.push('open'),
      newThread: () => calls.push('new'),
      quit: () => calls.push('quit'),
    },
  });
  assert.equal(template, true);
  assert.equal(menus.length, 1);
  menus[0]!.events['menu-will-show']!();
  tray.update({
    needsYou: 2,
    running: 3,
    recentThreads: [{ threadId: 'a', title: 'A', project: null }],
    computerUse: { threadCount: 1 },
    bots: [{ botId: 'main', threadId: 't-main', name: 'Main', role: 'main' }],
  });
  assert.equal(menus.length, 1);
  assert.equal(tips.at(-1), 'GOAT 2 (Dev) · 3 running · Needs you 2');
  menus[0]!.events['menu-will-close']!();
  assert.equal(menus.length, 2);
  const items = menus[1]!.items;
  for (const label of ['Stop all computer use (1)', 'Needs you 2', 'Main', 'A', 'New Thread', 'Quit']) {
    const item = items.find(i => i.label === label)!;
    (item.click as () => void)();
  }
  click();
  assert.deepEqual(calls, ['stop-cu', 'inbox', 'bot:main', 'a', 'new', 'quit', 'open']);
  tray.destroy();
  assert.equal(destroyed, true);
});

it('rebuilds the unchanged menu when native UI language changes', async () => {
  const { setDesktopUiStrings } = await import('../i18n/desktopText.ts');
  const menus: MenuItemConstructorOptions[][] = [];
  const tips: string[] = [];
  const image = { addRepresentation() {}, setTemplateImage() {} } as unknown as NativeImage;
  const tray = installDesktopTray({
    platform: 'linux', appName: 'GOAT', createImage: () => image,
    createTray: () => ({ setContextMenu() {}, setToolTip: tip => tips.push(tip), on() {}, destroy() {} }),
    buildMenu: items => { menus.push(items); return { on() {} } as MenuPort; },
    actions: { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} },
  });
  try {
    assert.equal(setDesktopUiStrings({ locale: 'ko', strings: { trayNeedsYouOther: '확인이 필요해요 {count}', trayRunningOther: '{name} · {count}개 실행 중' } }), true);
    tray.refresh();
    assert.equal(menus.at(-1)?.[0]?.label, '확인이 필요해요 0');
    assert.equal(tips.at(-1), 'GOAT · 0개 실행 중');
  } finally {
    setDesktopUiStrings({ locale: 'en', strings: {} });
    tray.destroy();
  }
});

it('WL-313: updates active Computer Use stop and status via updateComputerUse without clobbering existing tray items', () => {
  const menus: MenuItemConstructorOptions[][] = [];
  const image = { addRepresentation() {}, setTemplateImage() {} } as unknown as NativeImage;
  const tray = installDesktopTray({
    platform: 'linux',
    appName: 'GOAT',
    createImage: () => image,
    createTray: () => ({ setContextMenu() {}, setToolTip() {}, on() {}, destroy() {} }),
    buildMenu: items => { menus.push(items); return { on() {} } as MenuPort; },
    actions: { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} },
  });
  tray.update({
    needsYou: 1,
    running: 2,
    recentThreads: [{ threadId: 't1', title: 'Task 1', project: null }],
  });
  tray.updateComputerUse({
    threadCount: 1,
    statusText: 'Global Esc unavailable on Wayland — use tray Stop',
  });
  const activeMenu = menus.at(-1)!;
  assert.equal(activeMenu[0]?.label, 'Stop all computer use (1)');
  assert.equal(activeMenu[1]?.label, 'Global Esc unavailable on Wayland — use tray Stop');
  assert.equal(activeMenu[1]?.enabled, false);
  assert.ok(activeMenu.some((i) => i.label === 'Task 1'));

  tray.updateComputerUse(null);
  const clearedMenu = menus.at(-1)!;
  assert.equal(clearedMenu.some((i) => i.label?.includes('Stop all computer use')), false);
  assert.ok(clearedMenu.some((i) => i.label === 'Task 1'));
  tray.destroy();
});

it('adds Needs you N to the tooltip while anything waits on the person', () => {
  assert.equal(trayToolTip('GOAT', { running: 2, needsYou: 0 }), 'GOAT · 2 running');
  assert.equal(trayToolTip('GOAT', { running: 2, needsYou: 3 }), 'GOAT · 2 running · Needs you 3');
});
