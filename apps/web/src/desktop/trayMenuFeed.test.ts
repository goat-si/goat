import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentCursorSnapshot } from '@goat2/contracts-rs';
import type { BotProfile, ThreadCard, TurnItem } from '../host/wire.ts';
import type { AgentCursorFrameEvent } from '@goat2/client';
import type { HostClient } from '../host/client.ts';
import type { ThreadView } from '../host/store.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import type { DesktopTrayAction, Goat2DesktopBridge } from '../env.d.ts';
import { setNotificationBadge } from '../notifications/badge.ts';
import { deriveTrayMenu, routeTrayAction, startTrayMenuFeed } from './trayMenuFeed.ts';
import { threadKey } from '../host/threadIdentity.ts';

const card = (id: string, values: Partial<ThreadCard> = {}): ThreadCard => ({ id, title: id, updatedAt: id, archivedAt: null, parent: null, ...values }) as ThreadCard;

const desktopCuaTool = (threadId: string, toolName = 'computer_use.click', input: unknown = { app: 'Notes' }): TurnItem =>
  ({
    id: `item-${threadId}-${toolName}`,
    threadId,
    type: 'dynamic_tool',
    toolName,
    input,
    status: 'running',
  }) as unknown as TurnItem;

const cursorEvent = (
  threadId: string,
  targetId: string,
  phase: AgentCursorSnapshot['phase'],
  sequence = 1,
): AgentCursorFrameEvent => ({
  threadId,
  subId: 's1',
  snapshot: {
    identity: {
      environmentId: 'local',
      runId: 'run-1',
      turnId: 'turn-1',
      targetId,
      generation: 1,
      sequence,
    },
    phase,
    point: { fx: 0.5, fy: 0.5 },
    label: 'Scout',
  },
});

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
  it('routes equal local and remote IDs to distinct recent threads', () => {
    const machine = { nodeId: 'peer', name: 'Peer' };
    const menu = deriveTrayMenu([card('same'), card('same', { machine })], 0);
    expect(menu.recentThreads.map((entry) => entry.threadId).sort()).toEqual([threadKey('same', machine), 'same'].sort());
  });
  it('selects latest eligible cards and counts active runs', () => {
    const cards = [card('a'), card('b', { activeRunId: 'run' }), card('c', { archivedAt: 'now' }), card('d', { sideChatOf: 'x' })];
    expect(deriveTrayMenu(cards, 4)).toEqual({
      needsYou: 4,
      running: 1,
      recentThreads: [
        { threadId: 'b', title: 'b', project: null, status: 'running' },
        { threadId: 'a', title: 'a', project: null },
      ],
    });
  });

  it('uses the owning checkout in Tray Thread Hub without a projects feed', () => {
    const cwd = "/scratch/38ad751d-d84f-a82d-eac1-d8c789da2d91";
    const item = card("peer", { projectId: null, machine: { nodeId: "remote", name: "Remote" },
      engine: { cwd } as ThreadCard["engine"], checkout: { mainRoot: "/work/goat2" } });
    expect(deriveTrayMenu([item], 0).recentThreads[0]?.project).toBe("goat2");
  });

  it('derives Tray Thread Hub project, status, and machine metadata', () => {
    const cards = [
      card('t-run', {
        title: 'Build feature',
        activeRunId: 'run-1',
        projectId: 'proj-1',
        engine: { kind: 'codex', cwd: '/Users/dev/goat' } as unknown as ThreadCard['engine'],
        machine: { nodeId: 'mac-studio', name: 'Mac Studio' },
        updatedAt: '2026-12-13T10:00:00Z',
      }),
      card('t-wait', {
        title: 'Approve PR',
        status: 'needs_you',
        projectId: null,
        engine: { kind: 'codex', cwd: '/Users/dev/other-repo' } as unknown as ThreadCard['engine'],
        updatedAt: '2026-12-13T09:00:00Z',
      }),
    ];
    const menu = deriveTrayMenu(cards, 1, {
      projects: [{ id: 'proj-1', title: 'GOAT 2', deletedAt: null }],
    });
    expect(menu.recentThreads).toEqual([
      {
        threadId: threadKey('t-run', { nodeId: 'mac-studio' }),
        title: 'Build feature',
        project: 'GOAT 2',
        status: 'running',
        machine: 'Mac Studio',
      },
      {
        threadId: 't-wait',
        title: 'Approve PR',
        project: 'other-repo',
        status: 'needs_you',
      },
    ]);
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
    const desktopScreenRunItem = desktopCuaTool(
      't-work',
      'goat_screen_run',
      { code: "const app = await screen.app({ name: 'Notes' }); await app.click(1);" },
    );
    const workView: ThreadView = {
      ...viewWithRunning('t-work', { 'item-1': desktopScreenRunItem }),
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

  it('never misclassifies browser screen_cell (with or without engine) or browser screen_run as desktop computer use', () => {
    const cards = [
      card('t-browser-builtin', { activeRunId: 'run-1', status: 'running', updatedAt: '2026-12-01T11:00:00Z' }),
      card('t-browser-undef', { activeRunId: 'run-2', status: 'running', updatedAt: '2026-12-01T11:01:00Z' }),
      card('t-browser-run', { activeRunId: 'run-3', status: 'running', updatedAt: '2026-12-01T11:02:00Z' }),
      card('t-desktop-run', { activeRunId: 'run-4', status: 'running', updatedAt: '2026-12-01T11:03:00Z' }),
    ];
    const builtinCell = {
      id: 'cell-builtin',
      threadId: 't-browser-builtin',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'input',
      engine: 'builtin',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const undefinedEngineCell = {
      id: 'cell-undef',
      threadId: 't-browser-undef',
      type: 'screen_cell',
      status: 'running',
      cellStatus: 'running',
      action: 'input',
      durationMs: 0,
      images: [],
    } as unknown as TurnItem;
    const browserScreenRun = desktopCuaTool(
      't-browser-run',
      'goat_screen_run',
      { code: 'const tab = await screen.tab(); await tab.click(1);' },
    );
    const desktopScreenRun = desktopCuaTool(
      't-desktop-run',
      'goat_screen_run',
      { code: "const app = await screen.app({ name: 'Notes' }); await app.click(1);" },
    );
    const mixedTabAndAppRun = desktopCuaTool(
      't-mixed-run',
      'goat_screen_run',
      { code: "const tab = await screen.tab(); const app = await screen.app({ name: 'Notes' }); await app.click(1);" },
    );

    const browserOnlyMenu = deriveTrayMenu(cards.slice(0, 3), 0, {
      threads: {
        't-browser-builtin': viewWithRunning('t-browser-builtin', { 'cell-builtin': builtinCell }),
        't-browser-undef': viewWithRunning('t-browser-undef', { 'cell-undef': undefinedEngineCell }),
        't-browser-run': viewWithRunning('t-browser-run', { 'run-browser': browserScreenRun }),
      },
    });
    expect(browserOnlyMenu.computerUse).toBeUndefined();

    const mixedMenu = deriveTrayMenu(
      [...cards, card('t-mixed-run', { activeRunId: 'run-5', status: 'running', updatedAt: '2026-12-01T11:04:00Z' })],
      0,
      {
        threads: {
          't-browser-builtin': viewWithRunning('t-browser-builtin', { 'cell-builtin': builtinCell }),
          't-browser-undef': viewWithRunning('t-browser-undef', { 'cell-undef': undefinedEngineCell }),
          't-browser-run': viewWithRunning('t-browser-run', { 'run-browser': browserScreenRun }),
          't-desktop-run': viewWithRunning('t-desktop-run', { 'run-desktop': desktopScreenRun }),
          't-mixed-run': viewWithRunning('t-mixed-run', { 'run-mixed': mixedTabAndAppRun }),
        },
      },
    );
    expect(mixedMenu.computerUse).toEqual({ threadCount: 2 });
  });

  it('counts live cards with active desktop CUA cursors even when their ThreadView is absent', () => {
    const cards = [
      card('t-live', { activeRunId: 'run-1', status: 'running' }),
      card('t-archived', { activeRunId: 'run-2', status: 'running', archivedAt: '2026-12-01T10:00:00Z' }),
      card('t-fenced', { activeRunId: 'run-3', status: 'running', fenced: { reason: 'io' } as unknown as NonNullable<ThreadCard['fenced']> }),
    ];
    const menu = deriveTrayMenu(cards, 0, {
      threads: {},
      activeDesktopCursorThreadIds: new Set(['t-live', 't-archived', 't-fenced']),
    });
    expect(menu.computerUse).toEqual({ threadCount: 1 });
  });

  it('excludes remote machine cards from local-only tray active computer use counts (C-P0-1)', () => {
    const remoteMachine = { nodeId: 'peer-studio', name: 'Mac Studio' };
    const remoteKey = threadKey('t-remote', remoteMachine);
    const cards = [
      card('t-remote', { activeRunId: 'run-r', status: 'running', machine: remoteMachine }),
      card('t-local', { activeRunId: 'run-l', status: 'running' }),
    ];
    const remoteItem = desktopCuaTool('t-remote', 'computer_use.click', { app: 'Safari' });
    const localItem = desktopCuaTool('t-local', 'computer_use.click', { app: 'Notes' });

    const remoteOnlyMenu = deriveTrayMenu([cards[0]!], 0, {
      threads: {
        [remoteKey]: viewWithRunning(remoteKey, { 'item-r': remoteItem }),
      },
      activeDesktopCursorThreadIds: new Set([remoteKey]),
    });
    expect(remoteOnlyMenu.computerUse).toBeUndefined();

    const mixedMenu = deriveTrayMenu(cards, 0, {
      threads: {
        [remoteKey]: viewWithRunning(remoteKey, { 'item-r': remoteItem }),
        't-local': viewWithRunning('t-local', { 'item-l': localItem }),
      },
      activeDesktopCursorThreadIds: new Set([remoteKey, 't-local']),
    });
    expect(mixedMenu.computerUse).toEqual({ threadCount: 1 });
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
    const desktopToolItem = desktopCuaTool('t-work', 'computer_use.click');
    const threads: Record<string, ThreadView> = {
      't-work': viewWithRunning('t-work', { 'item-1': desktopToolItem }),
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
    const desktopToolItem = desktopCuaTool('t-cu', 'computer_use.click');
    const snapshot = {
      state: {
        cards: {
          't-cu': card('t-cu', { activeRunId: 'run-cu', status: 'running' }),
          't-other': card('t-other', { activeRunId: 'run-other', status: 'running' }),
        },
        bots: {},
        threads: {
          't-cu': viewWithRunning('t-cu', { 'item-1': desktopToolItem }),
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
    let opsPinned = false;
    let emergencyStopped = false;
    let openAsks = 0;
    const desktopToolItem = desktopCuaTool('a', 'computer_use.click');
    const client = {
      getSnapshot: () => ({
        connection: 'open',
        computerUseState: { emergencyStopped, reason: emergencyStopped ? 'Stopped' : null, stoppedAt: emergencyStopped ? 1 : null },
        state: {
          cardsCaughtUp: true,
          cards: {
            a: card('a', { activeRunId: 'run-a', status: 'running', ...(openAsks > 0 ? { openAsks, needsYou: { kind: 'approval', summary: 'Approve' } } : {}) }),
            't-main': card('t-main', { kind: 'bot', botId: 'main' }),
            't-ops': card('t-ops', { kind: 'bot', botId: 'ops', ...(opsPinned ? { pinnedAt: '2026-12-01T00:00:00Z' } : {}) }),
          },
          bots: {
            main: bot('main', 'Main', 'main', 't-main'),
            ops: bot('ops', 'Ops', 'member', 't-ops'),
          },
          threads: {
            a: viewWithRunning('a', { 'item-1': desktopToolItem }),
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
      get: () => ({ pinned: [], railBots: [] }),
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

    // Tray needsYou tracks live host cards independently of OS notification badge muting.
    openAsks = 5;
    setNotificationBadge(0);
    // A pin made on any device.
    opsPinned = true;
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

    // Muting OS notification banners (setNotificationBadge(0)) must never zero Tray needsYou.
    setNotificationBadge(0);
    vi.advanceTimersByTime(1500);
    expect(send).toHaveBeenCalledTimes(2);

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

  it('observes running-item transitions, desktop cursor updates, and bounded background watches for unopened CUA sessions', () => {
    vi.useFakeTimers();
    const send = vi.fn();
    let wakeCards = () => {};
    let wakeClient = () => {};
    let emitCursor: (ev: AgentCursorFrameEvent) => void = () => {};
    let emitCursorReset: (threadId: string | null) => void = () => {};

    const watched = new Set<string>();
    const unwatchedLog: string[] = [];
    const cardsMap: Record<string, ThreadCard> = {
      'bg-1': card('bg-1', { activeRunId: 'run-bg-1', status: 'running', updatedAt: '2026-12-01T12:00:00Z' }),
      'bg-remote': card('bg-remote', {
        activeRunId: 'run-remote',
        status: 'running',
        updatedAt: '2026-12-01T12:01:00Z',
        machine: { nodeId: 'remote-1', name: 'Remote' } as unknown as NonNullable<ThreadCard['machine']>,
      }),
    };
    const threadsMap: Record<string, ThreadView> = {};

    const client = {
      getSnapshot: () => ({
        connection: 'open',
        computerUseState: { emergencyStopped: false, reason: null, stoppedAt: null },
        state: {
          cardsCaughtUp: true,
          cards: { ...cardsMap },
          bots: {},
          threads: { ...threadsMap },
        },
      }),
      watchCards: (fn: () => void) => {
        wakeCards = fn;
        return () => {};
      },
      subscribe: (fn: () => void) => {
        wakeClient = fn;
        return () => {};
      },
      subscribeAgentCursor: (fn: (ev: AgentCursorFrameEvent) => void) => {
        emitCursor = fn;
        return () => {};
      },
      subscribeAgentCursorReset: (fn: (threadId: string | null) => void) => {
        emitCursorReset = fn;
        return () => {};
      },
      watchThread: (threadId: string) => {
        watched.add(threadId);
        // Simulate synchronous client.subscribe wake inside watchThread (must not infinitely recurse).
        wakeClient();
        return () => {
          watched.delete(threadId);
          unwatchedLog.push(threadId);
          wakeClient();
        };
      },
    } as unknown as HostClient;

    const ui = { set: vi.fn(), get: () => ({ pinned: [], railBots: [] }), subscribe: () => () => {} } as unknown as UiStore;
    const bridge = {
      platform: 'darwin',
      setNotificationBadge: vi.fn().mockResolvedValue(undefined),
      setTrayMenu: send,
      onTrayAction: () => () => {},
    } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });

    const stop = startTrayMenuFeed(client, ui, bridge);
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0]?.[0].computerUse).toBeUndefined();
    // Watches local running background thread, never remote machines.
    expect([...watched]).toEqual(['bg-1']);

    // Running-item start in view.running triggers tray refresh via client.subscribe without watchCards.
    vi.advanceTimersByTime(1500);
    threadsMap['bg-1'] = viewWithRunning('bg-1', {
      'tool-1': desktopCuaTool('bg-1', 'computer_use.click'),
    });
    wakeClient();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[1]?.[0].computerUse).toEqual({ threadCount: 1 });

    // Running-item completion clears computerUse via client.subscribe without watchCards.
    vi.advanceTimersByTime(1500);
    threadsMap['bg-1'] = viewWithRunning('bg-1', {});
    wakeClient();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(3);
    expect(send.mock.calls[2]?.[0].computerUse).toBeUndefined();

    // Browser cursor frames on bg-1 do NOT trigger computerUse or flush.
    vi.advanceTimersByTime(1500);
    emitCursor(cursorEvent('bg-1', 'tab:1', 'moving', 1));
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(3);

    // Desktop CUA cursor on bg-1 triggers tray computerUse even if threadsMap has no view.
    delete threadsMap['bg-1'];
    emitCursor(cursorEvent('bg-1', 'desktop:Notes', 'acting', 2));
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(4);
    expect(send.mock.calls[3]?.[0].computerUse).toEqual({ threadCount: 1 });

    // Cursor reset clears computerUse.
    vi.advanceTimersByTime(1500);
    emitCursorReset('bg-1');
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(5);
    expect(send.mock.calls[4]?.[0].computerUse).toBeUndefined();

    // Finishing the run unwatches bg-1 cleanly.
    vi.advanceTimersByTime(1500);
    cardsMap['bg-1'] = card('bg-1', { status: 'idle', updatedAt: '2026-12-01T12:05:00Z' });
    wakeCards();
    vi.runOnlyPendingTimers();
    expect([...watched]).toEqual([]);
    expect(unwatchedLog).toEqual(['bg-1']);

    // Bounded cap: 10 running local cards only watch the 8 most recently updated, and dispose unwatches all.
    for (let i = 1; i <= 10; i++) {
      const id = `run-${String(i).padStart(2, '0')}`;
      cardsMap[id] = card(id, {
        activeRunId: `r-${i}`,
        status: 'running',
        updatedAt: `2026-12-01T13:${String(i).padStart(2, '0')}:00Z`,
      });
    }
    vi.advanceTimersByTime(1500);
    wakeCards();
    vi.runOnlyPendingTimers();
    expect(watched.size).toBe(8);
    expect(watched.has('run-10')).toBe(true);
    expect(watched.has('run-03')).toBe(true);
    expect(watched.has('run-01')).toBe(false);

    stop();
    expect(watched.size).toBe(0);
  });
});

describe('tray Needs you count (N-0)', () => {
  it('keeps its background watches while their threads run, whatever thread was updated last', () => {
    vi.useFakeTimers();
    let wakeCards = () => {};
    const log: string[] = [];
    let cards: Record<string, ThreadCard> = {};
    const put = (id: string, patch: Partial<ThreadCard>) => { cards = { ...cards, [id]: card(id, { activeRunId: 'run-' + id, status: 'running', ...patch }) }; };
    for (let i = 10; i < 22; i++) put('t' + i, { updatedAt: '2026-12-01T12:00:' + i + 'Z' });
    const threads: Record<string, ThreadView> = {};
    const client = {
      getSnapshot: () => ({ connection: 'open', state: { cardsCaughtUp: true, cards, bots: {}, threads } }),
      watchCards: (fn: () => void) => { wakeCards = fn; return () => {}; },
      subscribe: () => () => {},
      watchThread: (id: string) => { log.push('+' + id); return () => log.push('-' + id); },
    } as unknown as HostClient;
    const ui = { set: vi.fn(), get: () => ({ pinned: [], railBots: [] }), subscribe: () => () => {} } as unknown as UiStore;
    const bridge = { platform: 'darwin', setTrayMenu: vi.fn(), onTrayAction: () => () => {} } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });
    const stop = startTrayMenuFeed(client, ui, bridge);
    const tick = () => { wakeCards(); vi.advanceTimersByTime(1500); };
    vi.advanceTimersByTime(1500);
    expect(log).toHaveLength(8);
    log.length = 0;
    for (let n = 0; n < 24; n++) {
      put('t' + (10 + (n % 12)), { updatedAt: '2026-12-01T12:01:' + String(10 + n) + 'Z' });
      tick();
    }
    expect(log).toEqual([]);
    // A thread that stops gives its place to one that still runs.
    cards = { ...cards, t21: card('t21', { status: 'idle' }) };
    tick();
    expect(log).toHaveLength(2);
    expect(log.map((entry) => entry[0]).sort()).toEqual(['+', '-']);
    expect(log).toContain('-t21');
    stop();
  });

  it('keeps the Stop row while a running local thread is watched by nobody', () => {
    vi.useFakeTimers();
    let wakeCards = () => {};
    let wakeClient = () => {};
    let cards: Record<string, ThreadCard> = {};
    let threads: Record<string, ThreadView> = {};
    let emergencyStopped = false;
    let catchesUp = true;
    for (let i = 10; i < 18; i++) cards['t' + i] = card('t' + i, { activeRunId: 'r', status: 'running', updatedAt: '2026-12-01T12:00:' + i + 'Z' });
    const live = (id: string, subId: string | null) => ({ ...viewWithRunning(id, {}), subId, caughtUp: true }) as ThreadView;
    const client = {
      getSnapshot: () => ({ connection: 'open', computerUseState: { emergencyStopped }, state: { cardsCaughtUp: true, cards, bots: {}, threads } }),
      watchCards: (fn: () => void) => { wakeCards = fn; return () => {}; },
      subscribe: (fn: () => void) => { wakeClient = fn; return () => {}; },
      watchThread: (id: string) => { threads = { ...threads, [id]: { ...live(id, 's-' + id), caughtUp: catchesUp } }; return () => { threads = { ...threads, [id]: live(id, null) }; }; },
    } as unknown as HostClient;
    const ui = { set: vi.fn(), get: () => ({ pinned: [], railBots: [] }), subscribe: () => () => {} } as unknown as UiStore;
    const setTrayMenu = vi.fn();
    const bridge = { platform: 'darwin', setTrayMenu, onTrayAction: () => () => {} } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });
    const stop = startTrayMenuFeed(client, ui, bridge);
    const shown = () => setTrayMenu.mock.calls.at(-1)?.[0].computerUse;
    const settle = () => vi.advanceTimersByTime(3000);
    settle();
    // Eight run and all are watched: ordinary work shows no row.
    expect(shown()).toBeUndefined();
    cards = { ...cards, old: card('old', { activeRunId: 'r', status: 'running', updatedAt: '2026-12-01T11:00:00Z' }) };
    wakeCards();
    settle();
    expect(shown()).toEqual({ threadCount: 1 });
    // Its own timeline opens, then closes and leaves the view behind.
    threads = { ...threads, old: live('old', 'timeline') };
    wakeClient();
    settle();
    expect(shown()).toBeUndefined();
    threads = { ...threads, old: live('old', null) };
    wakeClient();
    settle();
    expect(shown()).toEqual({ threadCount: 1 });
    emergencyStopped = true;
    wakeClient();
    settle();
    expect(shown()).toBeUndefined();
    emergencyStopped = false;
    // Another run ends and gives its watch to this one, which has reported nothing yet: the row stays until it catches up.
    catchesUp = false;
    cards = { ...cards, t10: card('t10', { status: 'idle' }) };
    wakeCards();
    settle();
    expect(threads.old).toMatchObject({ subId: 's-old', caughtUp: false });
    expect(shown()).toEqual({ threadCount: 1 });
    threads = { ...threads, old: live('old', 's-old') };
    wakeClient();
    settle();
    expect(shown()).toBeUndefined();
    // A remote thread is never this machine's to stop.
    cards = { ...cards, t10: card('t10', { activeRunId: 'r', status: 'running' }) };
    cards = { ...cards, old: { ...cards.old!, machine: { nodeId: 'peer', name: 'Peer' } } as ThreadCard };
    wakeCards();
    settle();
    expect(shown()).toBeUndefined();
    stop();
  });

  it('never enumerates the cards for streamed text', () => {
    vi.useFakeTimers();
    let wakeClient = () => {};
    let enumerations = 0;
    const cards = new Proxy({ t1: card('t1', { activeRunId: 'r', status: 'running' }) } as Record<string, ThreadCard>, {
      ownKeys: (target) => { enumerations++; return Reflect.ownKeys(target); },
    });
    let threads: Record<string, ThreadView> = { t1: viewWithRunning('t1', {}) };
    const client = {
      getSnapshot: () => ({ connection: 'open', state: { cardsCaughtUp: true, cards, bots: {}, threads } }),
      watchCards: () => () => {},
      subscribe: (fn: () => void) => { wakeClient = fn; return () => {}; },
      watchThread: () => () => {},
      getThreadDesktopAgentCursor: () => null,
    } as unknown as HostClient;
    const ui = { set: vi.fn(), get: () => ({ pinned: [], railBots: [] }), subscribe: () => () => {} } as unknown as UiStore;
    const bridge = { platform: 'darwin', setTrayMenu: vi.fn(), onTrayAction: () => () => {} } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });
    const stop = startTrayMenuFeed(client, ui, bridge);
    vi.advanceTimersByTime(1500);
    enumerations = 0;
    for (let n = 0; n < 60; n++) {
      threads = { ...threads, t1: { ...threads.t1!, streaming: { m: 'x'.repeat(n) } } };
      wakeClient();
    }
    expect(enumerations).toBe(0);
    stop();
  });

  it('counts what the host inbox counts, keeps the count with OS banners off, and stops watching the inbox on dispose', () => {
    vi.useFakeTimers();
    const send = vi.fn();
    const approval = { kind: 'approval', summary: 'Approve' } as ThreadCard['needsYou'];
    const cards = {
      p: card('p', { kind: 'bot', status: 'running' } as Partial<ThreadCard>),
      c: card('c', { parent: { threadId: 'p' } as ThreadCard['parent'], openAsks: 1, needsYou: approval }),
      o: card('o', { openAsks: 1, needsYou: approval }),
    };
    let inbox: ((feed: { loaded: boolean; items: unknown[]; unavailable: null }) => void) | null = null;
    const client = {
      getSnapshot: () => ({ connection: 'open', state: { cardsCaughtUp: true, cards, bots: {}, threads: {} } }),
      watchCards: () => () => {},
      watchInbox: (fn: typeof inbox) => { inbox = fn; return () => { inbox = null; }; },
    } as unknown as HostClient;
    const ui = { set: vi.fn(), get: () => ({ pinned: [], railBots: [] }), subscribe: () => () => {} } as unknown as UiStore;
    const setBadge = vi.fn().mockResolvedValue(undefined);
    const bridge = { platform: 'darwin', setNotificationBadge: setBadge, setTrayMenu: send, onTrayAction: () => () => {} } as unknown as Goat2DesktopBridge;
    vi.stubGlobal('window', { goat2Desktop: bridge });
    const stop = startTrayMenuFeed(client, ui, bridge);
    vi.runOnlyPendingTimers();
    expect(send.mock.calls.at(-1)?.[0].needsYou).toBe(2);
    // OS banners off zero the dock badge (ThreadNotifications); the tray keeps its own count.
    setNotificationBadge(0);
    inbox!({
      loaded: true,
      items: [
        { counted: false, from: { threadId: 'c' }, dock: { threadId: 'c', requestId: 'r1' }, routedTo: 'parent' },
        { counted: true, from: { threadId: 'o' }, dock: { threadId: 'o', requestId: 'r2' } },
      ],
      unavailable: null,
    });
    vi.advanceTimersByTime(2000);
    expect(send.mock.calls.at(-1)?.[0].needsYou).toBe(1);
    stop();
    expect(inbox).toBeNull();
  });
});
