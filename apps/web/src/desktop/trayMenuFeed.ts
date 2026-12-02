import { isKnownTurnItem } from '@goat2/contracts-rs';
import type { BotProfile, ThreadCard } from '../host/wire.ts';
import type { HostClient } from '../host/client.ts';
import { readComputerUseApps } from '../host/computerUseApps.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import { openThreadPatch } from '../notifications/ThreadNotifications.tsx';
import { watchNotificationBadge } from '../notifications/badge.ts';
import { botRows, cardsSettled, type HostState, type ThreadView } from '../host/store.ts';
import type { DesktopTrayBot, DesktopTrayComputerUse, Goat2DesktopBridge } from '../env.d.ts';

type Payload = Parameters<NonNullable<Goat2DesktopBridge['setTrayMenu']>>[0];
type Action = Parameters<Parameters<NonNullable<Goat2DesktopBridge['onTrayAction']>>[0]>[0];

const MAX_TRAY_BOTS = 20;
const MAX_COMPUTER_USE_SCAN_THREADS = 12;
const COMPUTER_USE_TOOL_PREFIXES = ['computer_use', 'computer.', 'screen_run', 'screen.'] as const;

export interface DeriveTrayMenuOptions {
  readonly bots?: Readonly<Record<string, BotProfile>>;
  readonly pinnedBotIds?: readonly string[];
  readonly railBotIds?: readonly string[];
  readonly threads?: Readonly<Record<string, ThreadView>>;
  readonly computerUseAppsByThread?: ReadonlyMap<string, readonly string[]>;
}

function isComputerUseRunningItem(item: ThreadView['running'][string]): boolean {
  if (!isKnownTurnItem(item)) return false;
  if (item.type === 'screen_cell') return true;
  if (item.type === 'dynamic_tool' && typeof item.toolName === 'string') {
    const lower = item.toolName.toLowerCase();
    return COMPUTER_USE_TOOL_PREFIXES.some((prefix) => lower.startsWith(prefix));
  }
  return false;
}

function openComputerUseAppsFromView(view: ThreadView | undefined): readonly string[] {
  if (!view || view.lines.length === 0) return [];
  const openByRequestId = new Map<string, string>();
  for (const line of view.lines) {
    if (line.type === 'request.opened' && line.computerUseApp?.app) {
      openByRequestId.set(line.requestId, line.computerUseApp.app);
    } else if (line.type === 'request.resolved') {
      openByRequestId.delete(line.requestId);
    }
  }
  return [...openByRequestId.values()];
}

export function collectActiveComputerUse(
  cards: readonly ThreadCard[],
  threads?: Readonly<Record<string, ThreadView>>,
  computerUseAppsByThread?: ReadonlyMap<string, readonly string[]>,
): { readonly threadIds: string[]; readonly appCount: number } {
  const threadIds: string[] = [];
  const apps = new Set<string>();

  for (const card of cards) {
    if (card.archivedAt !== null || card.fenced != null) continue;
    const isLive = Boolean(card.activeRunId) || card.status === 'running' || card.status === 'needs_you';
    const view = threads?.[card.id];
    let active = false;

    if (view) {
      for (const item of Object.values(view.running)) {
        if (isComputerUseRunningItem(item)) {
          active = true;
          break;
        }
      }
      if (isLive) {
        const pendingApps = openComputerUseAppsFromView(view);
        if (pendingApps.length > 0) {
          active = true;
          for (const app of pendingApps) apps.add(app);
        }
      }
    }

    if (isLive) {
      const granted = computerUseAppsByThread?.get(card.id);
      if (granted && granted.length > 0) {
        active = true;
        for (const app of granted) apps.add(app);
      }
    }

    if (active) threadIds.push(card.id);
  }

  return { threadIds, appCount: apps.size };
}

function deriveTrayBots(cards: readonly ThreadCard[], options?: DeriveTrayMenuOptions): DesktopTrayBot[] {
  const botsRecord = options?.bots ?? {};
  const cardRecord: Record<string, ThreadCard> = {};
  let hasBotCard = false;
  for (const card of cards) {
    cardRecord[card.id] = card;
    if (card.kind === 'bot' && card.botId) hasBotCard = true;
  }
  if (!hasBotCard && Object.keys(botsRecord).length === 0) return [];

  const rows = botRows({
    cardsSubId: null,
    cardsCaughtUp: true,
    cardCursor: null,
    cards: cardRecord,
    bots: { ...botsRecord },
    threads: {},
    toolOutput: {},
  });
  const byId = new Map(rows.map((row) => [row.botId, row]));
  const pinnedSet = new Set<string>([
    ...(options?.pinnedBotIds ?? []),
    ...(options?.railBotIds ?? []),
  ]);
  for (const row of rows) {
    if (row.card?.pinnedAt) pinnedSet.add(row.botId);
  }

  const ordered: DesktopTrayBot[] = [];
  const seen = new Set<string>();
  const pushRow = (botId: string) => {
    if (seen.has(botId) || ordered.length >= MAX_TRAY_BOTS) return;
    const row = byId.get(botId);
    if (!row || !row.threadId) return;
    seen.add(botId);
    ordered.push({
      botId: row.botId,
      threadId: row.threadId,
      name: Array.from(row.name).slice(0, 200).join(''),
      role: row.role,
      ...(pinnedSet.has(row.botId) ? { pinned: true } : {}),
    });
  };

  for (const row of rows) {
    if (row.role === 'main') pushRow(row.botId);
  }
  for (const botId of options?.pinnedBotIds ?? []) pushRow(botId);
  for (const botId of options?.railBotIds ?? []) pushRow(botId);
  for (const row of rows) {
    if (row.card?.pinnedAt) pushRow(row.botId);
  }

  return ordered;
}

export function deriveTrayMenu(
  cards: readonly ThreadCard[],
  needsYou: number,
  options?: DeriveTrayMenuOptions,
): Payload {
  const eligible = cards.filter(card => card.archivedAt === null && !card.sideChatOf && !card.parent);
  const recentThreads = eligible.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)).slice(0, 20)
    .map(card => ({ threadId: card.id, title: Array.from(card.title).slice(0, 200).join(''), project: null }));
  const activeComputerUse = collectActiveComputerUse(
    cards,
    options?.threads,
    options?.computerUseAppsByThread,
  );
  const computerUse: DesktopTrayComputerUse | undefined =
    activeComputerUse.threadIds.length > 0
      ? {
          threadCount: activeComputerUse.threadIds.length,
          ...(activeComputerUse.appCount > 0 ? { appCount: activeComputerUse.appCount } : {}),
        }
      : undefined;
  const bots = deriveTrayBots(cards, options);
  return {
    needsYou,
    recentThreads,
    running: cards.filter(card => Boolean(card.activeRunId) && !card.fenced).length,
    ...(computerUse !== undefined ? { computerUse } : {}),
    ...(bots.length > 0 ? { bots } : {}),
  };
}

export function routeTrayAction(
  action: Action,
  ui: UiStore,
  client: Pick<HostClient, 'getSnapshot'> & Partial<Pick<HostClient, 'command'>>,
  computerUseAppsByThread?: ReadonlyMap<string, readonly string[]>,
): void {
  if (action.kind === 'inbox') {
    ui.set({ mode: 'inbox' });
  } else if (action.kind === 'new-thread') {
    ui.set({ mode: 'threads', threadId: null });
  } else if (action.kind === 'open-thread') {
    ui.set(openThreadPatch(action.threadId, client.getSnapshot().state));
  } else if (action.kind === 'open-bot') {
    ui.set({ mode: 'bots', botId: action.botId, panelThreadId: null });
  } else if (action.kind === 'stop-all-computer-use') {
    const state: HostState = client.getSnapshot().state;
    const cards = Object.values(state.cards);
    const active = collectActiveComputerUse(cards, state.threads, computerUseAppsByThread);
    if (typeof client.command !== 'function') return;
    for (const threadId of active.threadIds) {
      void Promise.resolve(client.command({ type: 'stop_thread', threadId })).catch(() => undefined);
      for (const app of computerUseAppsByThread?.get(threadId) ?? []) {
        void Promise.resolve(
          client.command({ type: 'revoke_computer_use_app', threadId, app }),
        ).catch(() => undefined);
      }
    }
  }
}

/** Watch card frames even while Chromium is hidden; coalesce bursts cleanly. */
export function startTrayMenuFeed(client: HostClient, ui: UiStore, bridge: Goat2DesktopBridge): () => void {
  const setTrayMenu = bridge.setTrayMenu;
  const onTrayAction = bridge.onTrayAction;
  if (!setTrayMenu || !onTrayAction) return () => {};
  let needsYou = 0;
  let sent = '';
  let timer: ReturnType<typeof setTimeout> | undefined;
  let dirty = false;
  let disposed = false;
  let computerUseAppsSupported = false;
  let scannedKey = '';
  let scanSeq = 0;
  const approvedAppsByThread = new Map<string, readonly string[]>();

  const refreshApprovedApps = (cards: readonly ThreadCard[]) => {
    if (!computerUseAppsSupported || typeof client.command !== 'function') {
      if (approvedAppsByThread.size > 0) {
        approvedAppsByThread.clear();
        scannedKey = '';
      }
      return;
    }
    const liveLocal = cards
      .filter(
        (card) =>
          card.archivedAt === null &&
          card.fenced == null &&
          card.machine == null &&
          (Boolean(card.activeRunId) || card.status === 'running' || card.status === 'needs_you'),
      )
      .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
      .slice(0, MAX_COMPUTER_USE_SCAN_THREADS);
    const nextKey = liveLocal.map((card) => `${card.id}:${card.activeRunId ?? card.status}`).join('|');
    if (nextKey === scannedKey) return;
    scannedKey = nextKey;
    const seq = ++scanSeq;
    const liveIds = new Set(liveLocal.map((card) => card.id));
    for (const threadId of [...approvedAppsByThread.keys()]) {
      if (!liveIds.has(threadId)) approvedAppsByThread.delete(threadId);
    }
    if (liveLocal.length === 0) return;

    void Promise.all(
      liveLocal.map(async (card) => {
        try {
          const result = await readComputerUseApps(true, card.id, (body) => client.command(body));
          return { threadId: card.id, apps: result ? result.apps.map((entry) => entry.app) : [] };
        } catch {
          return { threadId: card.id, apps: [] };
        }
      }),
    ).then((entries) => {
      if (disposed || seq !== scanSeq || !computerUseAppsSupported) return;
      let changed = false;
      for (const entry of entries) {
        const prev = approvedAppsByThread.get(entry.threadId) ?? [];
        const same =
          prev.length === entry.apps.length && prev.every((value, idx) => value === entry.apps[idx]);
        if (!same) {
          changed = true;
          if (entry.apps.length > 0) approvedAppsByThread.set(entry.threadId, entry.apps);
          else approvedAppsByThread.delete(entry.threadId);
        }
      }
      if (changed) schedule();
    });
  };

  const flush = () => {
    if (disposed) return;
    dirty = false;
    const snapshot = client.getSnapshot();
    const ready = snapshot.connection === 'open' && cardsSettled(snapshot.state);
    const cards = ready ? Object.values(snapshot.state.cards) : [];
    refreshApprovedApps(cards);
    const uiState = typeof ui.get === 'function' ? ui.get() : undefined;
    const menu = deriveTrayMenu(cards, needsYou, {
      bots: ready ? snapshot.state.bots : {},
      pinnedBotIds: uiState?.pinned ?? [],
      railBotIds: uiState?.railBots ?? [],
      threads: ready ? snapshot.state.threads : {},
      computerUseAppsByThread: approvedAppsByThread,
    });
    const key = JSON.stringify(menu);
    if (key !== sent) {
      setTrayMenu(menu);
      sent = key;
    }
    timer = setTimeout(() => {
      timer = undefined;
      if (dirty) flush();
    }, 1500);
  };

  const schedule = () => {
    dirty = true;
    if (!timer) {
      timer = setTimeout(flush, 0);
    }
  };

  // The action listener is registered before the first payload tells main that this renderer is ready.
  const offAction = onTrayAction((action) => routeTrayAction(action, ui, client, approvedAppsByThread));
  const offBadge = watchNotificationBadge((count) => {
    needsYou = count;
    schedule();
  });
  const offCards = client.watchCards(schedule);
  const offUi = typeof ui.subscribe === 'function' ? ui.subscribe(schedule) : () => {};
  const offComputerUseCap =
    typeof client.watchComputerUseAppsCapability === 'function'
      ? client.watchComputerUseAppsCapability((enabled) => {
          const next = enabled === true;
          if (next === computerUseAppsSupported) return;
          computerUseAppsSupported = next;
          scannedKey = '';
          if (!next) approvedAppsByThread.clear();
          schedule();
        })
      : () => {};

  return () => {
    disposed = true;
    if (timer) clearTimeout(timer);
    offComputerUseCap();
    offUi();
    offCards();
    offBadge();
    offAction();
  };
}
