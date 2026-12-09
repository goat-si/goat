import { desktopText, desktopPluralId } from "../i18n/desktopText.ts";
// Adapted from apps/desktop/src/tray/DesktopTray.ts:32-160, 180-262 @ 916b5ccc1b2.
import type { NativeImage, MenuItemConstructorOptions } from 'electron';
import { createTrayMenuGate, menuUpdatesWhileOpen } from './trayMenuGate.ts';
import { trayMenuTemplate, type TrayMenuActions } from './trayMenu.ts';
import type { TrayComputerUse, TrayMenuPayload } from './trayMenuPayload.ts';
import * as assets from './trayAssets.ts';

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
  if (menu.needsYou <= 0) return running;
  return running + " · " + desktopText(desktopPluralId("trayNeedsYou", menu.needsYou), { count: menu.needsYou });
}
export function installDesktopTray(deps: TrayDependencies) {
  const image = deps.createImage();
  const mac = deps.platform === 'darwin';
  const first = mac ? assets.template : deps.platform === 'linux' ? assets.linux : assets.normal;
  image.addRepresentation({ scaleFactor: 1, dataURL: first });
  if (deps.platform !== 'linux') image.addRepresentation({ scaleFactor: 2, dataURL: mac ? assets.template2x : assets.normal2x });
  if (mac) image.setTemplateImage(true);
  const tray = deps.createTray(image);
  const empty: TrayMenuPayload = { needsYou: 0, running: 0, recentThreads: [] };
  const gate = createTrayMenuGate(empty, menu => {
    const built = deps.buildMenu(trayMenuTemplate(menu, deps.actions, deps.platform));
    if (!menuUpdatesWhileOpen(deps.platform)) {
      built.on('menu-will-show', gate.opened);
      built.on('menu-will-close', gate.closed);
    }
    tray.setContextMenu(built);
  }, menuUpdatesWhileOpen(deps.platform));
  tray.on('click', deps.actions.openApp);
  let latest = empty;
  const update = (menu: TrayMenuPayload) => {
    latest = menu;
    tray.setToolTip(trayToolTip(deps.appName, menu));
    gate.update(menu);
  };
  const updateComputerUse = (computerUse: TrayComputerUse | null) => {
    latest = { ...latest, computerUse };
    gate.update(latest);
  };
  update(empty);
  const refresh = () => {
    tray.setToolTip(trayToolTip(deps.appName, latest));
    gate.reapply();
  };
  return { update, updateComputerUse, refresh, destroy: () => tray.destroy() };
}
