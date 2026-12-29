import assert from 'node:assert/strict';
import { it } from 'node:test';
import { installDesktopTray, trayToolTip, type MenuPort } from './DesktopTray.ts';
import { trayLabel } from './trayMenu.ts';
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

it('configures platform-specific tray icon representations across darwin, win32, and linux', () => {
  for (const platform of ['darwin', 'win32', 'linux'] as const) {
    const reps: Array<{ scaleFactor: number; width?: number; height?: number; dataURL?: string }> = [];
    let templateImage = false;
    const image = {
      addRepresentation: (rep: { scaleFactor: number; width?: number; height?: number; dataURL?: string }) => reps.push(rep),
      setTemplateImage: (value: boolean) => { templateImage = value; },
    } as unknown as NativeImage;
    const tray = installDesktopTray({
      platform,
      appName: 'GOAT 2',
      createImage: () => image,
      createTray: () => ({ setContextMenu() {}, setToolTip() {}, on() {}, destroy() {} }),
      buildMenu: () => ({ on() {} }) as MenuPort,
      actions: { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} },
    });
    if (platform === 'darwin') {
      assert.equal(templateImage, true);
      assert.deepEqual(reps.map((r) => r.scaleFactor), [1, 2]);
    } else if (platform === 'win32') {
      assert.equal(templateImage, false);
      assert.deepEqual(reps.map((r) => [r.scaleFactor, r.width, r.height]), [[1, 16, 16], [2, 32, 32]]);
    } else {
      assert.equal(templateImage, false);
      assert.deepEqual(reps.map((r) => r.scaleFactor), [1]);
    }
    tray.destroy();
  }
});

it('guards destroyed tray against late updates, refreshes, clicks, and duplicate destroy calls', () => {
  let setMenuCalls = 0, setTipCalls = 0, destroyCalls = 0, openCalls = 0;
  let onClick: () => void = () => {};
  const image = { addRepresentation() {}, setTemplateImage() {} } as unknown as NativeImage;
  const tray = installDesktopTray({
    platform: 'win32',
    appName: 'GOAT 2',
    createImage: () => image,
    createTray: () => ({
      setContextMenu: () => { setMenuCalls += 1; },
      setToolTip: () => { setTipCalls += 1; },
      on: (_e, fn) => { onClick = fn; },
      destroy: () => { destroyCalls += 1; },
    }),
    buildMenu: () => ({ on() {} }) as MenuPort,
    actions: { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp: () => { openCalls += 1; }, newThread() {}, quit() {} },
  });
  const initialMenuCalls = setMenuCalls;
  const initialTipCalls = setTipCalls;
  tray.destroy();
  tray.destroy();
  tray.update({ needsYou: 1, running: 1, recentThreads: [] });
  tray.updateComputerUse({ threadCount: 1 });
  tray.refresh();
  onClick();
  assert.equal(destroyCalls, 1);
  assert.equal(setMenuCalls, initialMenuCalls);
  assert.equal(setTipCalls, initialTipCalls);
  assert.equal(openCalls, 0);
});

it('sanitizes control/bidi characters and caps trayToolTip at 127 UTF-16 code units without splitting surrogates', () => {
  const dirty = trayToolTip('GOAT\u0007\u202e2', { running: 1, needsYou: 0 });
  assert.equal(dirty, 'GOAT 2 · 1 running');
  assert.equal(trayLabel('Safe\u0007\u202eTitle'), 'Safe Title');
  const emojiName = '😀'.repeat(80);
  const capped = trayToolTip(emojiName, { running: 1, needsYou: 2 });
  assert.ok(capped.length <= 127, `tooltip length ${capped.length} exceeded Win32 127-code-unit limit`);
  assert.equal(capped.endsWith('…'), true);
  // Must not contain unpaired UTF-16 surrogate halves.
  assert.equal(capped.isWellFormed(), true);
});

it('skips redundant setToolTip and updateComputerUse OS updates when values are unchanged', () => {
  const tips: string[] = [];
  let menuBuilds = 0;
  const image = { addRepresentation() {}, setTemplateImage() {} } as unknown as NativeImage;
  const tray = installDesktopTray({
    platform: 'linux',
    appName: 'GOAT 2',
    createImage: () => image,
    createTray: () => ({
      setContextMenu() {},
      setToolTip: (tip) => { tips.push(tip); },
      on() {},
      destroy() {},
    }),
    buildMenu: () => { menuBuilds += 1; return { on() {} } as MenuPort; },
    actions: { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} },
  });
  try {
    assert.equal(tips.length, 1);
    assert.equal(menuBuilds, 1);
    // Changing only recentThreads must not re-invoke tray.setToolTip.
    tray.update({ needsYou: 0, running: 0, recentThreads: [{ threadId: 't1', title: 'One', project: null }] });
    assert.equal(tips.length, 1);
    assert.equal(menuBuilds, 2);
    // Identical update must skip both tooltip and menu rebuild.
    tray.update({ needsYou: 0, running: 0, recentThreads: [{ threadId: 't1', title: 'One', project: null }] });
    assert.equal(tips.length, 1);
    assert.equal(menuBuilds, 2);
    // Unchanged computerUse (null -> null, active -> identical active) must skip menu rebuild.
    tray.updateComputerUse(null);
    assert.equal(menuBuilds, 2);
    tray.updateComputerUse({ threadCount: 1, statusText: 'Stop' });
    assert.equal(menuBuilds, 3);
    tray.updateComputerUse({ threadCount: 1, statusText: 'Stop' });
    assert.equal(menuBuilds, 3);
    // Changed counts update the tooltip once.
    tray.update({ needsYou: 1, running: 2, recentThreads: [] });
    assert.equal(tips.length, 2);
  } finally {
    tray.destroy();
  }
});
