import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BotProfile, ThreadCard, TurnItem } from '../host/wire.ts';
import type { HostClient } from '../host/client.ts';
import type { ThreadView } from '../host/store.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import type { DesktopTrayAction, Goat2DesktopBridge } from '../env.d.ts';
import { setNotificationBadge } from '../notifications/badge.ts';
import { deriveTrayMenu, routeTrayAction, startTrayMenuFeed } from './trayMenuFeed.ts';

const card = (id: string, values: Partial<ThreadCard> = {}): ThreadCard => ({ id, title: id, updatedAt: id, archivedAt: null, parent: null, ...values }) as ThreadCard;

const bot = (botId: string, name: string, role: 'main' | 'member', sessionThreadId: string): BotProfile =>
  ({ botId, name, purpose: '', face: 'neutral', role, sessionThreadId, defaultModelSelection: { providerInstanceId: 'p', model: 'm' } }) as unknown as BotProfile;

const viewWithRunning = (threadId: string, running: Record<string, TurnItem>): ThreadView => ({
  threadId,
  subId: 's1',
  caughtUp: true,
  cursor: null,
  lines: [],
  hasOlder: false,
  pageReqId: null,
  streaming: {},
  streamKinds: {},
  running,
  resetCount: 0,
  usage: null,
  checkpointFold: null,
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('desktop tray feed', () => {
  it('selects latest eligible cards and counts active runs', () => {
    const cards = [card('a'), card('b', { activeRunId: 'run' }), card('c', { archivedAt: 'now' }), card('d', { sideChatOf: 'x' })];
    expect(deriveTrayMenu(cards, 4)).toEqual({
      needsYou: 4,
      running: 1,
      recentThreads: [
        { threadId: 'b', title: 'b', project: null },
        { threadId: 'a', title: 'a', project: null },
      ],
    });
  });

  it('derives Main Bot and Pinned Bots plus active computer use counts', () => {
    const cards = [
      card('t-main', { kind: 'bot', botId: 'main', updatedAt: '2026-12-01T10:00:00Z' }),
      card('t-ops', { kind: 'bot', botId: 'ops', updatedAt: '2026-12-01T09:00:00Z' }),
      card('t-work', { activeRunId: 'run-1', status: 'running', updatedAt: '2026-12-01T11:00:00Z' }),
    ];
    const bots: Record<string, BotProfile> = {
      ops: bot('ops', 'Ops Bot', 'member', 't-ops'),
      main: bot('main', 'Main Bot', 'main', 't-main'),
      idle: bot('idle', 'Unpinned Bot', 'member', 't-idle'),
    };
    const screenCellItem = {
      id: 'item-1',
      threadId: 't-work',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'click',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const workView: ThreadView = {
      ...viewWithRunning('t-work', { 'item-1': screenCellItem }),
      lines: [
        {
          seq: 1,
          at: '2026-12-01T11:00:00Z',
          type: 'request.opened',
          requestId: 'req-cu-1',
          kind: 'approval',
          summary: 'Allow Safari',
          computerUseApp: { app: 'Safari' },
        },
        {
          seq: 2,
          at: '2026-12-01T11:00:01Z',
          type: 'request.opened',
          requestId: 'req-cu-2',
          kind: 'approval',
          summary: 'Allow Notes',
          computerUseApp: { app: 'Notes' },
        },
      ] as unknown as ThreadView['lines'],
    };
    const threads: Record<string, ThreadView> = {
      't-work': workView,
    };

    const menu = deriveTrayMenu(cards, 1, {
      bots,
      pinnedBotIds: ['ops'],
      threads,
    });

    expect(menu.computerUse).toEqual({ threadCount: 1, appCount: 2 });
    expect(menu.bots).toEqual([
      { botId: 'main', threadId: 't-main', name: 'Main Bot', role: 'main' },
      { botId: 'ops', threadId: 't-ops', name: 'Ops Bot', role: 'member', pinned: true },
    ]);
  });

  it('does not show computer use for ordinary running threads without active screen control', () => {
    const cards = [
      card('t-edit', { activeRunId: 'run-edit', status: 'running', updatedAt: '2026-12-01T11:00:00Z' }),
    ];
    const editTool = {
      id: 'item-edit',
      threadId: 't-edit',
      type: 'dynamic_tool',
      toolName: 'file_edit',
      status: 'running',
    } as unknown as TurnItem;
    const threads: Record<string, ThreadView> = {
      't-edit': viewWithRunning('t-edit', { 'item-edit': editTool }),
    };

    const menu = deriveTrayMenu(cards, 0, { threads });
    expect(menu.computerUse).toBeUndefined();
  });

  it('caps tray bots at 5 and suppresses active computer use when emergency-stopped', () => {
    const botIds = ['b1', 'b2', 'b3', 'b4', 'b5', 'b6'];
    const cards = [
      card('t-main', { kind: 'bot', botId: 'main', updatedAt: '2026-12-01T10:00:00Z' }),
      ...botIds.map((id, idx) =>
        card(`t-${id}`, { kind: 'bot', botId: id, updatedAt: `2026-12-01T09:0${idx}:00Z` }),
      ),
      card('t-work', { activeRunId: 'run-1', status: 'running', updatedAt: '2026-12-01T11:00:00Z' }),
    ];
    const bots: Record<string, BotProfile> = {
      main: bot('main', 'Main Bot', 'main', 't-main'),
      ...Object.fromEntries(botIds.map((id) => [id, bot(id, `Bot ${id}`, 'member', `t-${id}`)])),
    };
    const screenCellItem = {
      id: 'item-1',
      threadId: 't-work',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'click',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const threads: Record<string, ThreadView> = {
      't-work': viewWithRunning('t-work', { 'item-1': screenCellItem }),
    };

    const activeMenu = deriveTrayMenu(cards, 0, {
      bots,
      pinnedBotIds: botIds,
      threads,
      computerUseEmergencyStopped: false,
    });
    expect(activeMenu.bots).toHaveLength(5);
    expect(activeMenu.bots?.map((b) => b.botId)).toEqual(['main', 'b1', 'b2', 'b3', 'b4']);
    expect(activeMenu.computerUse).toEqual({ threadCount: 1 });

    const stoppedMenu = deriveTrayMenu(cards, 0, {
      bots,
      pinnedBotIds: botIds,
      threads,
      computerUseEmergencyStopped: true,
    });
    expect(stoppedMenu.computerUse).toBeUndefined();
  });

  it('routes inbox, new thread, thread picks, bot picks, and stop-all-computer-use via host stop_computer_use without killing agent turns', () => {
    const set = vi.fn();
    const command = vi.fn().mockResolvedValue({ ok: true });
    const stopComputerUse = vi.fn().mockResolvedValue({ ok: true });
    const screenCellItem = {
      id: 'item-1',
      threadId: 't-cu',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'click',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const snapshot = {
      state: {
        cards: {
          't-cu': card('t-cu', { activeRunId: 'run-cu', status: 'running' }),
          't-other': card('t-other', { activeRunId: 'run-other', status: 'running' }),
        },
        bots: {},
        threads: {
          't-cu': viewWithRunning('t-cu', { 'item-1': screenCellItem }),
          't-other': viewWithRunning('t-other', {}),
        },
      },
    };
    const clientWithHelper = {
      getSnapshot: () => snapshot,
      command,
      stopComputerUse,
    } as unknown as HostClient;
    const clientCommandOnly = {
      getSnapshot: () => snapshot,
      command,
    } as unknown as HostClient;
    const ui = { set } as unknown as UiStore;

    routeTrayAction({ kind: 'inbox' }, ui, clientWithHelper);
    routeTrayAction({ kind: 'new-thread' }, ui, clientWithHelper);
    routeTrayAction({ kind: 'open-thread', threadId: 'thread' }, ui, clientWithHelper);
    routeTrayAction({ kind: 'open-bot', botId: 'ops', threadId: 't-ops' }, ui, clientWithHelper);
    routeTrayAction({ kind: 'stop-all-computer-use' }, ui, clientWithHelper);
    routeTrayAction({ kind: 'stop-all-computer-use' }, ui, clientCommandOnly);

    expect(set.mock.calls).toEqual([
      [{ mode: 'inbox' }],
      [{ mode: 'threads', threadId: null }],
      [{ mode: 'threads', threadId: 'thread' }],
      [{ mode: 'bots', botId: 'ops', panelThreadId: null }],
    ]);
    expect(stopComputerUse.mock.calls).toEqual([['Stopped from desktop tray']]);
    expect(command.mock.calls).toEqual([
      [{ type: 'stop_computer_use', reason: 'Stopped from desktop tray' }],
    ]);
    expect(command.mock.calls.some(([cmd]) => cmd?.type === 'stop_thread')).toBe(false);
  });

  it('subscribes before publishing, tracks badge, pinned bots and computerUseState transitions, coalesces and disposes', () => {
    vi.useFakeTimers();
    const send = vi.fn();
    const offAction = vi.fn();
    const offCards = vi.fn();
    const offClient = vi.fn();
    const offUi = vi.fn();
    let wake = () => {};
    let wakeClient = () => {};
    let wakeUi = () => {};
    let action: ((a: DesktopTrayAction) => void) | undefined;
    let pinned: string[] = [];
    let emergencyStopped = false;
    const screenCellItem = {
      id: 'item-1',
      threadId: 'a',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'click',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const client = {
      getSnapshot: () => ({
        connection: 'open',
        computerUseState: { emergencyStopped, reason: emergencyStopped ? 'Stopped' : null, stoppedAt: emergencyStopped ? 1 : null },
        state: {
          cardsCaughtUp: true,
          cards: {
            a: card('a', { activeRunId: 'run-a', status: 'running' }),
            't-main': card('t-main', { kind: 'bot', botId: 'main' }),
            't-ops': card('t-ops', { kind: 'bot', botId: 'ops' }),
          },
          bots: {
            main: bot('main', 'Main', 'main', 't-main'),
            ops: bot('ops', 'Ops', 'member', 't-ops'),
          },
          threads: {
            a: viewWithRunning('a', { 'item-1': screenCellItem }),
          },
        },
      }),
      watchCards: (fn: () => void) => {
        wake = fn;
        return offCards;
      },
      subscribe: (fn: () => void) => {
        wakeClient = fn;
        return offClient;
      },
    } as unknown as HostClient;
    const set = vi.fn();
    const ui = {
      set,
      get: () => ({ pinned, railBots: [] }),
      subscribe: (fn: () => void) => {
        wakeUi = fn;
        return offUi;
      },
    } as unknown as UiStore;
    const bridge = {
      platform: 'darwin',
      setNotificationBadge: vi.fn().mockResolvedValue(undefined),
      setTrayMenu: send,
      onTrayAction: (fn: (a: DesktopTrayAction) => void) => {
        action = fn;
        return offAction;
      },
    } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });
    const stop = startTrayMenuFeed(client, ui, bridge);
    expect(action).toBeDefined();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0]?.[0].bots).toEqual([
      { botId: 'main', threadId: 't-main', name: 'Main', role: 'main' },
    ]);
    expect(send.mock.calls[0]?.[0].computerUse).toEqual({ threadCount: 1 });

    setNotificationBadge(5);
    pinned = ['ops'];
    wakeUi();
    wake();
    wake();
    vi.advanceTimersByTime(1500);
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[1]?.[0].needsYou).toBe(5);
    expect(send.mock.calls[1]?.[0].bots).toEqual([
      { botId: 'main', threadId: 't-main', name: 'Main', role: 'main' },
      { botId: 'ops', threadId: 't-ops', name: 'Ops', role: 'member', pinned: true },
    ]);
    expect(send.mock.calls[1]?.[0].computerUse).toEqual({ threadCount: 1 });

    // Unrelated client.subscribe notifications do not schedule a flush
    vi.advanceTimersByTime(1500);
    wakeClient();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(2);

    // Transitioning computerUseState.emergencyStopped schedules a tray update without watchCards firing
    emergencyStopped = true;
    wakeClient();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(3);
    expect(send.mock.calls[2]?.[0].computerUse).toBeUndefined();

    action?.({ kind: 'inbox' });
    expect(set).toHaveBeenCalledWith({ mode: 'inbox' });
    action?.({ kind: 'open-bot', botId: 'ops', threadId: 't-ops' });
    expect(set).toHaveBeenCalledWith({ mode: 'bots', botId: 'ops', panelThreadId: null });

    stop();
    expect(offAction).toHaveBeenCalledOnce();
    expect(offCards).toHaveBeenCalledOnce();
    expect(offClient).toHaveBeenCalledOnce();
    expect(offUi).toHaveBeenCalledOnce();
    vi.runAllTimers();
    expect(send).toHaveBeenCalledTimes(3);
  });
});
