import { desktopText, desktopPluralId } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/tray/DesktopTray.ts:32-160, 180-262 @ 916b5ccc1b2.
import type { NativeImage, MenuItemConstructorOptions } from 'electron';
import { createTrayMenuGate, menuUpdatesWhileOpen } from './trayMenuGate.ts';
import { trayMenuTemplate, type TrayMenuActions } from './trayMenu.ts';
import type { TrayComputerUse, TrayMenuPayload } from './trayMenuPayload.ts';
import * as assets from './trayAssets.ts';

const CONTROL_AND_BIDI = /[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]+/gu;
// Win32 NOTIFYICONDATAW.szTip holds at most 127 UTF-16 code units plus NUL terminator.
const MAX_TRAY_TOOLTIP_UTF16 = 127;

function sanitizeToolTip(raw: string): string {
  const clean = raw.replace(CONTROL_AND_BIDI, ' ').replace(/\s+/gu, ' ').trim();
  if (clean.length <= MAX_TRAY_TOOLTIP_UTF16) return clean;
  const kept: string[] = [];
  let units = 0;
  for (const ch of clean) {
    if (units + ch.length > MAX_TRAY_TOOLTIP_UTF16 - 1) break;
    kept.push(ch);
    units += ch.length;
  }
  return kept.join('').trimEnd() + '…';
}

export interface TrayPort {
  setContextMenu(menu: MenuPort): void;
  setToolTip(text: string): void;
  on(event: 'click', handler: () => void): unknown;
  destroy(): void;
}
export interface MenuPort { on(event: 'menu-will-show' | 'menu-will-close', handler: () => void): unknown }
export interface TrayDependencies {
  platform: NodeJS.Platform;
  appName: string;
  createImage(): NativeImage;
  createTray(image: NativeImage): TrayPort;
  buildMenu(items: MenuItemConstructorOptions[]): MenuPort;
  actions: TrayMenuActions;
}

/** The tray tooltip: the running count, then "Needs you N" while anything waits on the person (N-2 badge sync). */
export function trayToolTip(appName: string, menu: Pick<TrayMenuPayload, 'running' | 'needsYou'>): string {
  const running = desktopText(desktopPluralId("trayRunning", menu.running), { name: appName, count: menu.running });
  if (menu.needsYou <= 0) return sanitizeToolTip(running);
  return sanitizeToolTip(
    running + " · " + desktopText(desktopPluralId("trayNeedsYou", menu.needsYou), { count: menu.needsYou }),
  );
}

export function installDesktopTray(deps: TrayDependencies) {
  const image = deps.createImage();
  const mac = deps.platform === 'darwin';
  if (mac) {
    image.addRepresentation({ scaleFactor: 1, dataURL: assets.template });
    image.addRepresentation({ scaleFactor: 2, dataURL: assets.template2x });
    image.setTemplateImage(true);
  } else if (deps.platform === 'linux') {
    // AppIndicator/StatusNotifier panels expect a single 32x32 PNG representation.
    image.addRepresentation({ scaleFactor: 1, dataURL: assets.linux });
  } else {
    // Windows SM_CXSMICON 16x16 @1x and 32x32 @2x high-contrast badge works on dark, light, and Custom taskbars.
    image.addRepresentation({ scaleFactor: 1, width: 16, height: 16, dataURL: assets.normal });
    image.addRepresentation({ scaleFactor: 2, width: 32, height: 32, dataURL: assets.normal2x });
  }
  const tray = deps.createTray(image);
  const empty: TrayMenuPayload = { needsYou: 0, running: 0, recentThreads: [] };
  let destroyed = false;
  const gate = createTrayMenuGate(empty, menu => {
    if (destroyed) return;
    const built = deps.buildMenu(trayMenuTemplate(menu, deps.actions, deps.platform));
    if (!menuUpdatesWhileOpen(deps.platform)) {
      built.on('menu-will-show', gate.opened);
      built.on('menu-will-close', gate.closed);
    }
    tray.setContextMenu(built);
  }, menuUpdatesWhileOpen(deps.platform));
  tray.on('click', () => {
    if (!destroyed) deps.actions.openApp();
  });
  let latest = empty;
  let lastToolTip: string | null = null;
  const syncToolTip = (menu: TrayMenuPayload) => {
    const nextTip = trayToolTip(deps.appName, menu);
    if (nextTip === lastToolTip) return;
    lastToolTip = nextTip;
    tray.setToolTip(nextTip);
  };
  const sameComputerUse = (a: TrayComputerUse | null | undefined, b: TrayComputerUse | null | undefined): boolean => {
    const left = a ?? null;
    const right = b ?? null;
    if (left === right) return true;
    if (left === null || right === null) return false;
    return left.threadCount === right.threadCount && left.appCount === right.appCount && left.statusText === right.statusText;
  };
  const update = (menu: TrayMenuPayload) => {
    if (destroyed) return;
    latest = menu;
    syncToolTip(menu);
    gate.update(menu);
  };
  const updateComputerUse = (computerUse: TrayComputerUse | null) => {
    if (destroyed || sameComputerUse(latest.computerUse, computerUse)) return;
    latest = { ...latest, computerUse };
    gate.update(latest);
  };
  update(empty);
  const refresh = () => {
    if (destroyed) return;
    syncToolTip(latest);
    gate.reapply();
  };
  const destroy = () => {
    if (destroyed) return;
    destroyed = true;
    tray.destroy();
  };
  return { update, updateComputerUse, refresh, destroy };
}
