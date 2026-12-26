import { beginNewThreadDraft } from "../newThreadDraft.ts";
import { isKnownTurnItem } from '@goat2/contracts-rs';
import type { BotProfile, ThreadCard } from '../host/wire.ts';
import { isDesktopComputerUseCursor } from '../host/agentCursor.ts';
import type { HostClient } from '../host/client.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import { openThreadPatch } from '../notifications/ThreadNotifications.tsx';
import { needsYouCount } from '../requests/needsYouCount.ts';
import { inboxCountReaderFor } from '../requests/inboxCountFeed.ts';
import { botRows, cardsSettled, type ThreadView } from '../host/store.ts';
import { pinnedBotIds } from "../bot-home/botHomeModel.ts";
import { botThreadKey } from "../host/cardSelectors.ts";
import { threadKey } from '../host/threadIdentity.ts';
import { isLiveThreadView } from '../preview-sessions/activeProjectionController.ts';
import { cardsSubscribeOf } from '../lib/cardsSubscribe.ts';
import { threadProjectLabel } from '../threads/threadProject.ts';
import type { Project } from '@goat2/contracts-rs';
import { poolMainReaderFor, poolMainRows, type PoolSnapshot } from '../bot-home/poolMainBot.ts';
import { poolBrainReaderFor, subscribeFailoverDismissals, visibleFailoverHere } from '../bot-home/poolBrain.ts';
import { t } from '../i18n/index.ts';
import type { PoolFailoverNotice } from '@goat2/contracts-rs';
import type { DesktopTrayBot, DesktopTrayComputerUse, Goat2DesktopBridge } from '../env.d.ts';

type Payload = Parameters<NonNullable<Goat2DesktopBridge['setTrayMenu']>>[0];
type Action = Parameters<Parameters<NonNullable<Goat2DesktopBridge['onTrayAction']>>[0]>[0];

const MAX_TRAY_BOTS = 5;
/** Background transcript watches are disabled (P0-1): tray uses foreground views, desktop cursors, and card/status metadata. */
const MAX_BACKGROUND_CUA_WATCHES = 0;
const STOP_COMPUTER_USE_REASON = 'Stopped from desktop tray';
const DESKTOP_CUA_TOOL_PREFIXES = ['computer_use', 'computer.', 'goat_computer_use', 'screen.app'] as const;
const SCREEN_RUN_TOOL_NAMES: ReadonlySet<string> = new Set([
  'screen_run',
  'goat_screen_run',
  'screen.run',
  'surface.screen_run',
]);

export interface DeriveTrayMenuOptions {
  readonly bots?: Readonly<Record<string, BotProfile>>;
  readonly pinnedBotIds?: readonly string[];
  readonly railBotIds?: readonly string[];
  readonly threads?: Readonly<Record<string, ThreadView>>;
  readonly activeDesktopCursorThreadIds?: ReadonlySet<string>;
  readonly computerUseEmergencyStopped?: boolean;
  /** A local thread runs that nobody watches: whether it drives the desktop is unknown, so the Stop row shows. */
  readonly unwatchedLocalRun?: boolean;
  /** The Pool's main bot on another desktop (host_status.poolMain): the tray's main row, as in the workspace. */
  readonly poolMain?: PoolSnapshot;
  /** The Pool's failover line, worded (trayPoolNotice). */
  readonly poolNotice?: string | null;
  /** Optional tracked projects for resolving friendly project names in the Tray Thread Hub. */
  readonly projects?: ReadonlyArray<Pick<Project, 'id' | 'title' | 'deletedAt'>>;
}

function normalizeToolName(raw: string): string {
  let lower = raw.trim().toLowerCase();
  for (const prefix of ['mcp__goat__', 'mcp_goat_', 'goat.', 'goat:']) {
    if (lower.startsWith(prefix)) {
      lower = lower.slice(prefix.length);
      break;
    }
  }
  return lower;
}

function extractScreenRunSource(input: unknown): string | null {
  if (typeof input === 'string') return input;
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  const rec = input as Record<string, unknown>;
  if (typeof rec.code === 'string') return rec.code;
  if (rec.args && typeof rec.args === 'object' && !Array.isArray(rec.args)) {
    const nested = rec.args as Record<string, unknown>;
    if (typeof nested.code === 'string') return nested.code;
  }
  if (rec.arguments && typeof rec.arguments === 'object' && !Array.isArray(rec.arguments)) {
    const nested = rec.arguments as Record<string, unknown>;
    if (typeof nested.code === 'string') return nested.code;
  }
  if (typeof rec.target === 'string') return rec.target;
  return null;
}

function screenRunTargetsDesktop(input: unknown): boolean {
  const source = extractScreenRunSource(input);
  if (source === null) return false;
  return /\bscreen\.app\b/i.test(source);
}

function isComputerUseRunningItem(item: ThreadView['running'][string]): boolean {
  if (!isKnownTurnItem(item)) return false;
  // screen_cell is emitted for browser screen.tab() cells too (often with engine: undefined),
  // so it must never be treated as standalone desktop computer use.
  if (item.type !== 'dynamic_tool' || typeof item.toolName !== 'string') return false;
  const lower = item.toolName.trim().toLowerCase();
  const normalized = normalizeToolName(lower);
  if (
    DESKTOP_CUA_TOOL_PREFIXES.some(
      (prefix) => lower.startsWith(prefix) || normalized.startsWith(prefix),
    )
  ) {
    return true;
  }
  if (SCREEN_RUN_TOOL_NAMES.has(lower) || SCREEN_RUN_TOOL_NAMES.has(normalized)) {
    return screenRunTargetsDesktop(item.input);
  }
  if (
    normalized === 'goat_call' &&
    item.input &&
    typeof item.input === 'object' &&
    !Array.isArray(item.input)
  ) {
    const rec = item.input as Record<string, unknown>;
    if (typeof rec.path === 'string') {
      const pathLower = rec.path.trim().toLowerCase();
      if (DESKTOP_CUA_TOOL_PREFIXES.some((prefix) => pathLower.startsWith(prefix))) return true;
      if (SCREEN_RUN_TOOL_NAMES.has(pathLower)) return screenRunTargetsDesktop(rec.args ?? rec);
    }
  }
  return false;
}

const NO_APPS: readonly string[] = [];
/** The apps by log: a thread's lines array stays the same while its text streams. */
const openAppsByLines = new WeakMap<object, readonly string[]>();

function openComputerUseAppsFromView(view: ThreadView | undefined): readonly string[] {
  if (!view || view.lines.length === 0) return NO_APPS;
  const known = openAppsByLines.get(view.lines);
  if (known) return known;
  const openByRequestId = new Map<string, string>();
  for (const line of view.lines) {
    if (line.type === 'request.opened' && line.computerUseApp?.app) {
      openByRequestId.set(line.requestId, line.computerUseApp.app);
    } else if (line.type === 'request.resolved') {
      openByRequestId.delete(line.requestId);
    }
  }
  const apps = openByRequestId.size === 0 ? NO_APPS : [...openByRequestId.values()];
  openAppsByLines.set(view.lines, apps);
  return apps;
}

export function collectActiveComputerUse(
  cards: readonly ThreadCard[],
  threads?: Readonly<Record<string, ThreadView>>,
  activeDesktopCursorThreadIds?: ReadonlySet<string>,
): { readonly threadIds: string[]; readonly appCount: number } {
  const threadIds: string[] = [];
  const apps = new Set<string>();

  for (const card of cards) {
    // Tray "Stop all computer use" only targets the local host; remote machine sessions are
    // controlled from their own thread controls so local tray never mis-stops the local host.
    if (card.archivedAt !== null || card.fenced != null || card.machine != null) continue;
    const isLive = Boolean(card.activeRunId) || card.status === 'running' || card.status === 'needs_you';
    const key = threadKey(card.id, card.machine);
    const view = threads?.[key];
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

    if (isLive && activeDesktopCursorThreadIds?.has(key)) {
      active = true;
    }

    if (active) threadIds.push(key);
  }

  return { threadIds, appCount: apps.size };
}

function deriveTrayBots(cards: readonly ThreadCard[], options?: DeriveTrayMenuOptions): DesktopTrayBot[] {
  const botsRecord = options?.bots ?? {};
  const cardRecord: Record<string, ThreadCard> = {};
  let hasBotCard = false;
  for (const card of cards) {
    cardRecord[threadKey(card.id, card.machine)] = card;
    if (card.kind === 'bot' && card.botId) hasBotCard = true;
  }
  if (!hasBotCard && Object.keys(botsRecord).length === 0) return [];

  const poolMain = options?.poolMain ?? null;
  // The feed passes cards and bots only once they are settled (flush: cardsSettled).
  const rows = poolMain ? poolMainRows(cardRecord, poolMain) : botRows({ cardsCaughtUp: true, cards: cardRecord, bots: { ...botsRecord } });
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
    // The Pool's main bot on another desktop: its machine-scoped thread and where it runs.
    const machine = row.card?.machine ?? null;
    ordered.push({
      botId: row.botId,
      threadId: machine ? threadKey(row.threadId, machine) : row.threadId,
      name: Array.from(row.name).slice(0, 200).join(''),
      role: row.role,
      ...(pinnedSet.has(row.botId) ? { pinned: true } : {}),
      ...(machine && poolMain ? { machine: Array.from(machine.name || machine.nodeId).slice(0, 200).join('') } : {}),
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

/** The tray's failover line for a notice, with machine names from the cards (a machine no card names shows its id). */
export function trayPoolNotice(notice: PoolFailoverNotice | null, cards: readonly ThreadCard[]): string | null {
  if (!notice) return null;
  const name = (nodeId: string) => cards.find((card) => card.machine?.nodeId === nodeId)?.machine?.name || nodeId;
  const line = notice.answeredBy
    ? t('botPool.trayFailoverStandIn', { sleeping: name(notice.sleepingMachine), answering: name(notice.answeredBy) })
    : t('botPool.trayFailoverNobody', { sleeping: name(notice.sleepingMachine) });
  return Array.from(line).slice(0, 200).join('');
}

export function deriveTrayMenu(
  cards: readonly ThreadCard[],
  needsYou: number,
  options?: DeriveTrayMenuOptions,
): Payload {
  const pool = options?.poolMain;
  const sessions = pool && new Set(poolMainRows(Object.fromEntries(cards.map((card) => [threadKey(card.id, card.machine), card])), pool).map(botThreadKey));
  const eligible = cards.filter(card => card.archivedAt === null && !card.sideChatOf && !card.parent &&
    (!sessions || card.kind !== 'bot' || sessions.has(threadKey(card.id, card.machine))));
  const projects = options?.projects ?? [];
  const recentThreads = eligible.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)).slice(0, 20)
    .map(card => {
      const label = card.engine ? threadProjectLabel(card, projects).trim() : '';
      const project = label.length > 0 ? Array.from(label).slice(0, 120).join('') : null;
      const status: 'needs_you' | 'running' | 'idle' | undefined =
        card.status === 'needs_you'
          ? 'needs_you'
          : (Boolean(card.activeRunId) || card.status === 'running') && !card.fenced
            ? 'running'
            : undefined;
      const machineName = card.machine ? (card.machine.name.trim() || card.machine.nodeId) : '';
      return {
        threadId: threadKey(card.id, card.machine),
        title: Array.from(card.title).slice(0, 200).join(''),
        project,
        ...(status !== undefined ? { status } : {}),
        ...(machineName.length > 0 ? { machine: Array.from(machineName).slice(0, 120).join('') } : {}),
      };
    });
  const activeComputerUse = options?.computerUseEmergencyStopped === true
    ? { threadIds: [], appCount: 0 }
    : collectActiveComputerUse(cards, options?.threads, options?.activeDesktopCursorThreadIds);
  const computerUse: DesktopTrayComputerUse | undefined =
    activeComputerUse.threadIds.length > 0
      ? {
          threadCount: activeComputerUse.threadIds.length,
          ...(activeComputerUse.appCount > 0 ? { appCount: activeComputerUse.appCount } : {}),
        }
      : options?.unwatchedLocalRun === true && options.computerUseEmergencyStopped !== true
        ? { threadCount: 1 }
        : undefined;
  const bots = deriveTrayBots(cards, options);
  const poolNotice = options?.poolNotice ?? null;
  return {
    needsYou,
    recentThreads,
    running: cards.filter(card => Boolean(card.activeRunId) && !card.fenced).length,
    ...(computerUse !== undefined ? { computerUse } : {}),
    ...(bots.length > 0 ? { bots } : {}),
    ...(poolNotice ? { poolNotice } : {}),
  };
}

export function routeTrayAction(
  action: Action,
  ui: UiStore,
  client: Pick<HostClient, 'getSnapshot'> & Partial<Pick<HostClient, 'command' | 'stopComputerUse' | 'watchHostStatus'>>,
): void {
  if (action.kind === 'inbox') {
    ui.set({ mode: 'inbox' });
  } else if (action.kind === 'new-thread') {
    beginNewThreadDraft({ intent: 'default' });
    ui.set({ mode: 'threads', threadId: null });
  } else if (action.kind === 'open-thread') {
    ui.set(openThreadPatch(action.threadId, client.getSnapshot().state, poolMainReaderFor(client).snapshot()));
  } else if (action.kind === 'open-bot') {
    const pool = poolMainReaderFor(client).snapshot();
    if (pool && !poolMainRows(client.getSnapshot().state.cards, pool).some((row) =>
      row.botId === action.botId && botThreadKey(row) === action.threadId)) return;
    ui.set({ mode: 'bots', botId: action.botId, panelThreadId: null });
  } else if (action.kind === 'stop-all-computer-use') {
    if (typeof client.stopComputerUse === 'function') {
      void Promise.resolve(client.stopComputerUse(STOP_COMPUTER_USE_REASON)).catch(() => undefined);
    } else if (typeof client.command === 'function') {
      void Promise.resolve(client.command({ type: 'stop_computer_use', reason: STOP_COMPUTER_USE_REASON })).catch(() => undefined);
    }
  }
}

function isWatchableRunningLocalCard(card: ThreadCard): boolean {
  return (
    card.archivedAt === null &&
    card.fenced == null &&
    card.machine == null &&
    (Boolean(card.activeRunId) || card.status === 'running')
  );
}

/** Watch card frames even while Chromium is hidden; coalesce bursts cleanly. */
export function startTrayMenuFeed(client: HostClient, ui: UiStore, bridge: Goat2DesktopBridge): () => void {
  const setTrayMenu = bridge.setTrayMenu;
  const onTrayAction = bridge.onTrayAction;
  if (!setTrayMenu || !onTrayAction) return () => {};
  let sent = '';
  let timer: ReturnType<typeof setTimeout> | undefined;
  let dirty = false;
  let disposed = false;
  let syncingWatches = false;
  const watchedThreads = new Map<string, () => void>();
  /** Running local threads past this feed's watches as of the last flush, and those whose first watch since has to catch up. */
  let unwatchedIds: readonly string[] = [];
  const desktopCursorsByThread = new Map<string, Set<string>>();
  const poolMainReader = poolMainReaderFor(client);
  const poolBrainReader = poolBrainReaderFor(client);
  // "Needs you N" is the bell's total (N-0): the host's person inbox once loaded, independent of the OS banner mode.
  const inboxReader = inboxCountReaderFor(client);

  type HostSnapshotState = ReturnType<HostClient['getSnapshot']>['state'];

  // A cursor exists only for a watched thread, and a watched thread has its view here.
  const collectDesktopCursorThreadIds = ({ cards, threads }: HostSnapshotState): ReadonlySet<string> => {
    const ids = new Set<string>(desktopCursorsByThread.keys());
    if (typeof client.getThreadDesktopAgentCursor === 'function') {
      for (const key in threads) {
        const card = cards[key];
        if (card && card.machine == null && client.getThreadDesktopAgentCursor(key) !== null) ids.add(key);
      }
    }
    return ids;
  };

  /** The only cards computer use can be active on: those with a view here or a desktop cursor (collectActiveComputerUse). */
  const computerUseCandidates = ({ cards, threads }: HostSnapshotState, cursorIds: ReadonlySet<string>): ThreadCard[] => {
    const found: ThreadCard[] = [];
    for (const key of new Set([...Object.keys(threads), ...cursorIds])) {
      const card = cards[key];
      if (card) found.push(card);
    }
    return found;
  };

  /** Another view may watch a thread past the limit; one that nobody watches reports neither its cursor nor its calls. */
  const hasUnwatchedLocalRun = ({ threads }: HostSnapshotState): boolean => unwatchedIds.some((id) => !isLiveThreadView(threads[id]));

  const computeCuaReadinessSignature = (
    snapshot: ReturnType<HostClient['getSnapshot']>,
    precomputedCursorIds?: ReadonlySet<string>,
  ): string => {
    const ready = snapshot.connection === 'open' && cardsSettled(snapshot.state);
    const emergencyStopped = snapshot.computerUseState?.emergencyStopped === true;
    if (!ready) return `0:${emergencyStopped ? 1 : 0}`;
    if (emergencyStopped) return '1:1';
    // Runs on every host change, streamed text included: it looks at the few threads held here, never at every card.
    const cursorIds = precomputedCursorIds ?? collectDesktopCursorThreadIds(snapshot.state);
    const active = collectActiveComputerUse(computerUseCandidates(snapshot.state, cursorIds), snapshot.state.threads, cursorIds);
    const sortedIds = active.threadIds.length > 1 ? [...active.threadIds].sort() : active.threadIds;
    return `1:0:${active.appCount}:${hasUnwatchedLocalRun(snapshot.state) ? 1 : 0}:${sortedIds.join(',')}`;
  };

  let lastCuaSignature = computeCuaReadinessSignature(client.getSnapshot());

  const syncBackgroundWatches = (ready: boolean, cards: readonly ThreadCard[]) => {
    if (MAX_BACKGROUND_CUA_WATCHES <= 0) {
      unwatchedIds = [];
      return;
    }
    if (typeof client.watchThread !== 'function' || syncingWatches) return;
    syncingWatches = true;
    try {
      const desired = new Set<string>();
      const unwatched: string[] = [];
      if (ready && !disposed) {
        // A watched thread keeps its place while it runs; the newest others take the free places. Following the newest eight
        // instead swapped subscriptions with every update once more than eight threads ran, each a new transcript replay.
        // The emergency stop (useComputerUseSessions) has the same limit. A thread past both reports no computer use, so the
        // Stop row shows while there is one (hasUnwatchedLocalRun).
        const candidates = cards
          .filter(isWatchableRunningLocalCard)
          .sort((a, b) => Number(watchedThreads.has(b.id)) - Number(watchedThreads.has(a.id)) || b.updatedAt.localeCompare(a.updatedAt) || a.id.localeCompare(b.id));
        const { threads } = client.getSnapshot().state;
        for (const card of candidates) {
          const watch = desired.size < MAX_BACKGROUND_CUA_WATCHES;
          if (watch) desired.add(card.id);
          if (!watch || (unwatchedIds.includes(card.id) && !isLiveThreadView(threads[card.id]))) unwatched.push(card.id);
        }
      }
      unwatchedIds = unwatched;
      for (const [threadId, unwatch] of [...watchedThreads]) {
        if (!desired.has(threadId)) {
          watchedThreads.delete(threadId);
          unwatch();
        }
      }
      for (const threadId of desired) {
        if (!watchedThreads.has(threadId)) {
          watchedThreads.set(threadId, client.watchThread(threadId));
        }
      }
    } finally {
      syncingWatches = false;
    }
  };

  const flush = () => {
    if (disposed) return;
    dirty = false;
    let snapshot = client.getSnapshot();
    let ready = snapshot.connection === 'open' && cardsSettled(snapshot.state);
    let cards = ready ? Object.values(snapshot.state.cards) : [];
    syncBackgroundWatches(ready, cards);
    snapshot = client.getSnapshot();
    ready = snapshot.connection === 'open' && cardsSettled(snapshot.state);
    cards = ready ? Object.values(snapshot.state.cards) : [];
    const uiState = typeof ui.get === 'function' ? ui.get() : undefined;
    const computerUseEmergencyStopped = snapshot.computerUseState?.emergencyStopped === true;
    const activeDesktopCursorThreadIds = ready ? collectDesktopCursorThreadIds(snapshot.state) : undefined;
    lastCuaSignature = computeCuaReadinessSignature(snapshot, activeDesktopCursorThreadIds);
    const needsYou = ready ? needsYouCount(cards, inboxReader.get()) : 0;
    const poolMain = poolMainReader.snapshot();
    const menu = deriveTrayMenu(cards, needsYou, {
      bots: ready ? snapshot.state.bots : {},
      pinnedBotIds: ready ? pinnedBotIds(poolMain ? poolMainRows(snapshot.state.cards, poolMain) : botRows(snapshot.state)) : [],
      railBotIds: uiState?.railBots ?? [],
      threads: ready ? snapshot.state.threads : {},
      ...(activeDesktopCursorThreadIds && activeDesktopCursorThreadIds.size > 0
        ? { activeDesktopCursorThreadIds }
        : {}),
      computerUseEmergencyStopped,
      unwatchedLocalRun: ready && hasUnwatchedLocalRun(snapshot.state),
      ...(ready && poolMain ? { poolMain } : {}),
      ...(ready ? { poolNotice: trayPoolNotice(visibleFailoverHere(poolBrainReader.get()), cards) } : {}),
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

  const scheduleIfCuaChanged = () => {
    if (disposed || syncingWatches) return;
    const nextSignature = computeCuaReadinessSignature(client.getSnapshot());
    if (nextSignature !== lastCuaSignature) {
      lastCuaSignature = nextSignature;
      schedule();
    }
  };

  const foregroundThreadSubs = new Map<string, () => void>();
  const syncForegroundThreadSubs = () => {
    if (disposed || typeof client.subscribeThread !== 'function') return;
    const desired = new Set<string>(desktopCursorsByThread.keys());
    const uiState = typeof ui.get === 'function' ? ui.get() : undefined;
    if (uiState) {
      if (uiState.threadId) desired.add(uiState.threadId);
      if (uiState.panelThreadId) desired.add(uiState.panelThreadId);
      if (uiState.splitThreadId) desired.add(uiState.splitThreadId);
      if (uiState.mode === 'bots' && uiState.botId) {
        const snapshot = client.getSnapshot();
        const rows = botRows(snapshot.state);
        const activeBot = rows.find((row) => row.botId === uiState.botId);
        const key = activeBot ? botThreadKey(activeBot) : null;
        if (key) desired.add(key);
      }
    }
    for (const [threadId, off] of [...foregroundThreadSubs]) {
      if (!desired.has(threadId)) {
        foregroundThreadSubs.delete(threadId);
        off();
      }
    }
    for (const threadId of desired) {
      if (!foregroundThreadSubs.has(threadId)) {
        foregroundThreadSubs.set(threadId, client.subscribeThread(threadId, scheduleIfCuaChanged));
      }
    }
  };

  // The action listener is registered before the first payload tells main that this renderer is ready.
  const offAction = onTrayAction((action) => routeTrayAction(action, ui, client));
  const offCards = client.watchCards(schedule);
  const offClient = cardsSubscribeOf(client)(() => {
    syncForegroundThreadSubs();
    scheduleIfCuaChanged();
  });
  const offAgentCursor = typeof client.subscribeAgentCursor === 'function'
    ? client.subscribeAgentCursor((event) => {
        const targetId = event.snapshot.identity.targetId;
        if (isDesktopComputerUseCursor(event.snapshot)) {
          let targets = desktopCursorsByThread.get(event.threadId);
          const had = targets?.has(targetId) ?? false;
          if (!targets) {
            targets = new Set();
            desktopCursorsByThread.set(event.threadId, targets);
          }
          targets.add(targetId);
          if (!had) {
            syncForegroundThreadSubs();
            scheduleIfCuaChanged();
          }
        } else {
          const targets = desktopCursorsByThread.get(event.threadId);
          if (targets?.delete(targetId)) {
            if (targets.size === 0) desktopCursorsByThread.delete(event.threadId);
            syncForegroundThreadSubs();
            scheduleIfCuaChanged();
          }
        }
      })
    : () => {};
  const offAgentCursorReset = typeof client.subscribeAgentCursorReset === 'function'
    ? client.subscribeAgentCursorReset((threadId) => {
        if (threadId === null) {
          if (desktopCursorsByThread.size === 0) return;
          desktopCursorsByThread.clear();
        } else if (!desktopCursorsByThread.delete(threadId)) {
          return;
        }
        syncForegroundThreadSubs();
        scheduleIfCuaChanged();
      })
    : () => {};
  const offUi = typeof ui.subscribe === 'function'
    ? ui.subscribe(() => {
        syncForegroundThreadSubs();
        schedule();
      })
    : () => {};
  syncForegroundThreadSubs();
  // W2-Pool: the Pool's main bot on another desktop and the failover line follow host_status (both null with the Pool off).
  const offPoolMain = poolMainReader.subscribe(schedule);
  const offPoolBrain = poolBrainReader.subscribe(schedule);
  const offInbox = inboxReader.subscribe(schedule);
  const offDismissals = subscribeFailoverDismissals(schedule);
  schedule();

  return () => {
    disposed = true;
    if (timer) clearTimeout(timer);
    for (const off of foregroundThreadSubs.values()) off();
    foregroundThreadSubs.clear();
    offDismissals();
    offInbox();
    offPoolBrain();
    offPoolMain();
    offUi();
    offAgentCursorReset();
    offAgentCursor();
    offClient();
    offCards();
    offAction();
    syncingWatches = true;
    try {
      for (const unwatch of watchedThreads.values()) unwatch();
      watchedThreads.clear();
    } finally {
      syncingWatches = false;
    }
  };
}
