import { desktopText, desktopPluralId, type DesktopTranslator } from "../i18n/desktopText.ts";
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
export function trayLabel(text: string, limit = 40, fallback = desktopText("trayUntitledThread")): string {
  const chars = Array.from(text.replace(/\s+/g, ' ').trim());
  const short = chars.length > limit ? `${chars.slice(0, limit - 1).join('').trimEnd()}…` : chars.join('');
  return (short || fallback).replaceAll('&', '&&');
}
function orderTrayBots(bots: readonly TrayBot[]): TrayBot[] {
  const mainBots = bots.filter((bot) => bot.role === 'main');
  const pinnedBots = bots.filter((bot) => bot.role !== 'main');
  return [...mainBots, ...pinnedBots];
}
export function trayMenuTemplate(menu: TrayMenuPayload, actions: TrayMenuActions, platform: NodeJS.Platform, t: DesktopTranslator = desktopText): TrayMenuItem[] {
  const item = (thread: TrayThread): TrayMenuItem => {
    const subParts: string[] = [];
    if (thread.project !== null && thread.project.trim().length > 0) subParts.push(thread.project.trim());
    if (thread.machine && thread.machine.trim().length > 0) subParts.push(thread.machine.trim());
    const sublabel = platform === 'darwin' && subParts.length > 0 ? subParts.join(' · ') : undefined;
    const suffix = platform !== 'darwin' && subParts.length > 0 ? ` · ${subParts.join(' · ')}` : '';
    return {
      label: trayLabel(`${thread.title}${suffix}`, 40, t("trayUntitledThread")),
      ...(sublabel !== undefined ? { sublabel } : {}),
      click: () => actions.openThread(thread),
    };
  };
  const botItem = (bot: TrayBot): TrayMenuItem => {
    // The Pool's main bot on another desktop says where it runs (macOS sublabel, else in the label).
    const elsewhere = bot.machine !== undefined && bot.machine.length > 0 ? bot.machine : null;
    const sublabel = platform === 'darwin'
      ? (bot.role === 'main'
          ? (elsewhere !== null ? t("trayMainBotOn", { machine: elsewhere }) : t("trayMainBot"))
          : bot.pinned ? t("trayPinned") : undefined)
      : undefined;
    const name = platform !== 'darwin' && elsewhere !== null ? `${bot.name} · ${elsewhere}` : bot.name;
    return {
      label: trayLabel(name, 40, t("trayUntitledBot")),
      ...(sublabel !== undefined ? { sublabel } : {}),
      click: () => actions.openBot(bot),
    };
  };
  const activeComputerUseCount =
    menu.computerUse && menu.computerUse.threadCount > 0 ? menu.computerUse.threadCount : 0;
  const computerUseStatusText =
    activeComputerUseCount > 0 && typeof menu.computerUse?.statusText === 'string'
      ? menu.computerUse.statusText.trim()
      : '';
  const bots = menu.bots && menu.bots.length > 0 ? orderTrayBots(menu.bots).slice(0, 5) : [];
  const poolNotice = typeof menu.poolNotice === 'string' ? menu.poolNotice.trim() : '';
  const runningThreads = menu.recentThreads.filter((thread) => thread.status === 'running').slice(0, 5);
  const runningIds = new Set(runningThreads.map((thread) => thread.threadId));
  const threads = runningIds.size > 0
    ? menu.recentThreads.filter((thread) => !runningIds.has(thread.threadId))
    : menu.recentThreads;
  return [
    ...(activeComputerUseCount > 0 ? [
      { label: t(desktopPluralId("trayStopComputerUse", activeComputerUseCount), { count: activeComputerUseCount }), click: actions.stopAllComputerUse },
      ...(computerUseStatusText.length > 0 ? [{ label: trayLabel(computerUseStatusText, 64), enabled: false }] : []),
      { type: 'separator' as const },
    ] : []),
    { label: t(desktopPluralId("trayNeedsYou", menu.needsYou), { count: menu.needsYou }), click: actions.inbox },
    ...(bots.length || poolNotice.length ? [
      { type: 'separator' as const },
      { label: t("trayBots"), enabled: false },
      ...(poolNotice.length ? [{ label: trayLabel(poolNotice, 64), enabled: false }] : []),
      ...bots.map(botItem),
    ] : []),
    ...(runningThreads.length ? [
      { type: 'separator' as const },
      { label: t("trayRunningThreads"), enabled: false },
      ...runningThreads.map(item),
    ] : []),
    ...(threads.length ? [
      { type: 'separator' as const },
      { label: t("trayRecentThreads"), enabled: false },
      ...threads.slice(0, 5).map(item),
      ...(threads.length > 5 ? [{ label: t("trayMore"), submenu: threads.slice(5).map(item) }] : []),
    ] : []),
    { type: 'separator' },
    { label: t("trayOpen"), click: actions.openApp },
    { label: t("trayNewThread"), click: actions.newThread },
    { type: 'separator' },
    { label: t("trayQuit"), click: actions.quit },
  ];
}
