import type { TrayBot, TrayMenuPayload, TrayThread } from './trayMenuPayload.ts';

export interface TrayMenuActions {
  inbox(): void;
  openThread(thread: TrayThread): void;
  openBot(bot: TrayBot): void;
  stopAllComputerUse(): void;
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
function orderTrayBots(bots: readonly TrayBot[]): TrayBot[] {
  const mainBots = bots.filter((bot) => bot.role === 'main');
  const pinnedBots = bots.filter((bot) => bot.role !== 'main');
  return [...mainBots, ...pinnedBots];
}
export function trayMenuTemplate(menu: TrayMenuPayload, actions: TrayMenuActions, platform: NodeJS.Platform): TrayMenuItem[] {
  const item = (thread: TrayThread): TrayMenuItem => ({
    label: trayLabel(thread.title),
    ...(platform === 'darwin' && thread.project !== null ? { sublabel: thread.project } : {}),
    click: () => actions.openThread(thread),
  });
  const botItem = (bot: TrayBot): TrayMenuItem => {
    const sublabel = platform === 'darwin'
      ? (bot.role === 'main' ? 'Main bot' : bot.pinned ? 'Pinned' : undefined)
      : undefined;
    return {
      label: trayLabel(bot.name, 40, 'Untitled bot'),
      ...(sublabel !== undefined ? { sublabel } : {}),
      click: () => actions.openBot(bot),
    };
  };
  const activeComputerUseCount =
    menu.computerUse && menu.computerUse.threadCount > 0 ? menu.computerUse.threadCount : 0;
  const bots = menu.bots && menu.bots.length > 0 ? orderTrayBots(menu.bots).slice(0, 5) : [];
  const threads = menu.recentThreads;
  return [
    ...(activeComputerUseCount > 0 ? [
      { label: `■ Stop all computer use (${activeComputerUseCount})`, click: actions.stopAllComputerUse },
      { type: 'separator' as const },
    ] : []),
    { label: `Needs you ${menu.needsYou}`, click: actions.inbox },
    ...(bots.length ? [
      { type: 'separator' as const },
      { label: 'Bots', enabled: false },
      ...bots.map(botItem),
    ] : []),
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
