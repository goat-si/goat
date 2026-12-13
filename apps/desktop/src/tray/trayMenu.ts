import { desktopText, desktopPluralId, type DesktopTranslator } from "../i18n/desktopText.ts";
import type { TrayBot, TrayMenuPayload, TrayThread } from './trayMenuPayload.ts';

const CONTROL_AND_BIDI = /[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]+/gu;
const SEPARATOR = ' · ';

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

function cleanTrayText(text: string): string {
  return text.replace(CONTROL_AND_BIDI, ' ').replace(/\s+/gu, ' ').trim();
}

function truncateCodePoints(text: string, limit: number): string {
  const chars = Array.from(text);
  if (chars.length <= limit) return chars.join('');
  if (limit <= 1) return '…';
  return `${chars.slice(0, limit - 1).join('').trimEnd()}…`;
}

export function trayLabel(text: string, limit = 40, fallback = desktopText("trayUntitledThread")): string {
  const cleaned = cleanTrayText(text);
  const short = cleaned.length > 0 ? truncateCodePoints(cleaned, limit) : cleanTrayText(fallback);
  return short.replaceAll('&', '&&');
}

function trayLabelWithSuffix(base: string, suffixParts: readonly string[], limit: number, fallback: string): string {
  const baseClean = cleanTrayText(base) || cleanTrayText(fallback);
  const meta = suffixParts.map(cleanTrayText).filter((part) => part.length > 0).join(SEPARATOR);
  if (meta.length === 0) return trayLabel(baseClean, limit, fallback);
  const combined = `${baseClean}${SEPARATOR}${meta}`;
  if (Array.from(combined).length <= limit) return combined.replaceAll('&', '&&');
  const minTitleFloor = Math.max(8, Math.floor(limit / 2));
  const maxMetaBudget = Math.max(4, limit - minTitleFloor - SEPARATOR.length);
  const fittedMeta = truncateCodePoints(meta, maxMetaBudget);
  const titleBudget = Math.max(2, limit - SEPARATOR.length - Array.from(fittedMeta).length);
  const fittedTitle = truncateCodePoints(baseClean, titleBudget);
  return `${fittedTitle}${SEPARATOR}${fittedMeta}`.replaceAll('&', '&&');
}

function orderTrayBots(bots: readonly TrayBot[]): TrayBot[] {
  const mainBots = bots.filter((bot) => bot.role === 'main');
  const pinnedBots = bots.filter((bot) => bot.role !== 'main');
  return [...mainBots, ...pinnedBots];
}

export function trayMenuTemplate(menu: TrayMenuPayload, actions: TrayMenuActions, platform: NodeJS.Platform, t: DesktopTranslator = desktopText): TrayMenuItem[] {
  const item = (thread: TrayThread): TrayMenuItem => {
    const subParts: string[] = [];
    if (thread.project !== null) {
      const cleanedProject = cleanTrayText(thread.project);
      if (cleanedProject.length > 0) subParts.push(cleanedProject);
    }
    if (thread.machine) {
      const cleanedMachine = cleanTrayText(thread.machine);
      if (cleanedMachine.length > 0) subParts.push(cleanedMachine);
    }
    const sublabel = platform === 'darwin' && subParts.length > 0 ? subParts.join(SEPARATOR) : undefined;
    const label = platform === 'darwin'
      ? trayLabel(thread.title, 40, t("trayUntitledThread"))
      : trayLabelWithSuffix(thread.title, subParts, 40, t("trayUntitledThread"));
    return {
      label,
      ...(sublabel !== undefined ? { sublabel } : {}),
      click: () => actions.openThread(thread),
    };
  };
  const botItem = (bot: TrayBot): TrayMenuItem => {
    // The Pool's main bot on another desktop says where it runs (macOS sublabel, else in the label).
    const cleanedMachine = bot.machine !== undefined ? cleanTrayText(bot.machine) : '';
    const elsewhere = cleanedMachine.length > 0 ? cleanedMachine : null;
    const sublabel = platform === 'darwin'
      ? (bot.role === 'main'
          ? (elsewhere !== null ? t("trayMainBotOn", { machine: elsewhere }) : t("trayMainBot"))
          : bot.pinned ? t("trayPinned") : undefined)
      : undefined;
    const label = platform === 'darwin'
      ? trayLabel(bot.name, 40, t("trayUntitledBot"))
      : trayLabelWithSuffix(bot.name, elsewhere !== null ? [elsewhere] : [], 40, t("trayUntitledBot"));
    return {
      label,
      ...(sublabel !== undefined ? { sublabel } : {}),
      click: () => actions.openBot(bot),
    };
  };
  const activeComputerUseCount =
    menu.computerUse && menu.computerUse.threadCount > 0 ? menu.computerUse.threadCount : 0;
  const computerUseStatusText =
    activeComputerUseCount > 0 && typeof menu.computerUse?.statusText === 'string'
      ? cleanTrayText(menu.computerUse.statusText)
      : '';
  const bots = menu.bots && menu.bots.length > 0 ? orderTrayBots(menu.bots).slice(0, 5) : [];
  const poolNotice = typeof menu.poolNotice === 'string' ? cleanTrayText(menu.poolNotice) : '';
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
