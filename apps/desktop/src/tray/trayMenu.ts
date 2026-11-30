// Adapted from apps/desktop/src/tray/trayMenu.ts:10-73, 121-133 @ 916b5ccc1b2.
import type { TrayMenuPayload, TrayThread } from './trayMenuPayload.ts';

export interface TrayMenuActions {
  inbox(): void;
  openThread(thread: TrayThread): void;
  openApp(): void;
  newThread(): void;
  quit(): void;
}
export interface TrayMenuItem {
  label?: string;
  sublabel?: string;
  type?: 'separator' | 'header';
  enabled?: boolean;
  submenu?: TrayMenuItem[];
  click?: () => void;
}
export function trayLabel(text: string, limit = 40, fallback = 'Untitled thread'): string {
  const chars = Array.from(text.replace(/\s+/g, ' ').trim());
  const short = chars.length > limit ? `${chars.slice(0, limit - 1).join('').trimEnd()}…` : chars.join('');
  return (short || fallback).replaceAll('&', '&&');
}
export function trayMenuTemplate(menu: TrayMenuPayload, actions: TrayMenuActions, platform: NodeJS.Platform): TrayMenuItem[] {
  const item = (thread: TrayThread): TrayMenuItem => ({
    label: trayLabel(thread.title),
    ...(platform === 'darwin' && thread.project !== null ? { sublabel: thread.project } : {}),
    click: () => actions.openThread(thread),
  });
  const threads = menu.recentThreads;
  return [
    { label: `Needs you ${menu.needsYou}`, click: actions.inbox },
    ...(threads.length ? [
      { type: 'separator' as const },
      { label: 'Recent threads', enabled: false },
      ...threads.slice(0, 5).map(item),
      ...(threads.length > 5 ? [{ label: 'More', submenu: threads.slice(5).map(item) }] : []),
    ] : []),
    { type: 'separator' },
    { label: 'Open', click: actions.openApp },
    { label: 'New Thread', click: actions.newThread },
    { type: 'separator' },
    { label: 'Quit', click: actions.quit },
  ];
}
