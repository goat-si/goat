// Adapted from apps/web/src/desktopTray.test.ts @ 916b5ccc1b2.
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ThreadCard } from '../host/wire.ts';
import type { HostClient } from '../host/client.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import type { Goat2DesktopBridge } from '../env.d.ts';
import { setNotificationBadge } from '../notifications/badge.ts';
import { deriveTrayMenu, routeTrayAction, startTrayMenuFeed } from './trayMenuFeed.ts';

const card = (id: string, values: Partial<ThreadCard> = {}): ThreadCard => ({id, title:id, updatedAt:id, archivedAt:null, parent:null, ...values}) as ThreadCard;
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
describe('desktop tray feed', () => {
  it('selects latest eligible cards and counts active runs', () => {
    const cards = [card('a'), card('b', {activeRunId:'run'}), card('c', {archivedAt:'now'}), card('d', {sideChatOf:'x'})];
    expect(deriveTrayMenu(cards, 4)).toEqual({needsYou:4, running:1, recentThreads:[{threadId:'b', title:'b', project:null}, {threadId:'a', title:'a', project:null}]});
  });
  it('routes inbox, new thread, and thread picks', () => {
    const set = vi.fn();
    const client = {getSnapshot: () => ({state: {cards:{}, bots:{}}})} as unknown as HostClient;
    const ui = {set} as unknown as UiStore;
    routeTrayAction({kind:'inbox'}, ui, client);
    routeTrayAction({kind:'new-thread'}, ui, client);
    routeTrayAction({kind:'open-thread', threadId:'thread'}, ui, client);
    expect(set.mock.calls).toEqual([[{mode:'inbox'}], [{mode:'threads', threadId:null}], [{mode:'threads', threadId:'thread'}]]);
  });
  it('subscribes before publishing, tracks the actual badge, coalesces and disposes', () => {
    vi.useFakeTimers();
    const send = vi.fn(), offAction = vi.fn(), offCards = vi.fn();
    let wake = () => {}, action: ((a: any) => void) | undefined;
    const client = {getSnapshot: () => ({connection:'open', state:{cardsCaughtUp:true, cards:{a:card('a')}, bots:{}}}), watchCards: (fn: () => void) => {wake = fn; return offCards;}} as unknown as HostClient;
    const set = vi.fn();
    const ui = {set} as unknown as UiStore;
    const bridge = {platform:'darwin', setNotificationBadge: vi.fn().mockResolvedValue(undefined), setTrayMenu: send, onTrayAction: (fn: (a: any) => void) => {action = fn; return offAction;}} as unknown as Goat2DesktopBridge;
    vi.stubGlobal("window", {goat2Desktop: bridge});
    const stop = startTrayMenuFeed(client, ui, bridge);
    expect(action).toBeDefined();
    vi.runOnlyPendingTimers();
    expect(send).toHaveBeenCalledTimes(1);
    setNotificationBadge(5); wake(); wake();
    vi.advanceTimersByTime(1500);
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[1]![0].needsYou).toBe(5);
    action!({kind:'inbox'});
    expect(set).toHaveBeenCalledWith({mode:'inbox'});
    stop();
    expect(offAction).toHaveBeenCalledOnce();
    expect(offCards).toHaveBeenCalledOnce();
    vi.runAllTimers();
    expect(send).toHaveBeenCalledTimes(2);
  });
});
