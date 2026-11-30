// Adapted from apps/web/src/desktopTray.ts:27-78, 106-154, 168-202, 225-239 @ 916b5ccc1b2.
import type { ThreadCard } from '../host/wire.ts';
import type { HostClient } from '../host/client.ts';
import type { UiStore } from '../ui-state/uiState.ts';
import { openThreadPatch } from '../notifications/ThreadNotifications.tsx';
import { watchNotificationBadge } from '../notifications/badge.ts';
import { cardsSettled } from '../host/store.ts';
import type { Goat2DesktopBridge } from '../env.d.ts';

type Payload = Parameters<NonNullable<Goat2DesktopBridge['setTrayMenu']>>[0];
type Action = Parameters<Parameters<NonNullable<Goat2DesktopBridge['onTrayAction']>>[0]>[0];

export function deriveTrayMenu(cards: readonly ThreadCard[], needsYou: number): Payload {
  const eligible = cards.filter(card => card.archivedAt === null && !card.sideChatOf && !card.parent);
  const recentThreads = eligible.sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)).slice(0, 20)
    .map(card => ({threadId: card.id, title: Array.from(card.title).slice(0, 200).join(''), project: null}));
  return {needsYou, recentThreads, running: cards.filter(card => Boolean(card.activeRunId) && !card.fenced).length};
}
export function routeTrayAction(action: Action, ui: UiStore, client: Pick<HostClient, 'getSnapshot'>): void {
  if (action.kind === 'inbox') ui.set({mode: 'inbox'});
  else if (action.kind === 'new-thread') ui.set({mode: 'threads', threadId: null});
  else if (action.kind === 'open-thread') ui.set(openThreadPatch(action.threadId, client.getSnapshot().state));
}
/** Watch card frames even while Chromium is hidden; coalesce bursts like the v1 scheduler. */
export function startTrayMenuFeed(client: HostClient, ui: UiStore, bridge: Goat2DesktopBridge): () => void {
  if (!bridge.setTrayMenu || !bridge.onTrayAction) return () => {};
  let needsYou = 0, sent = '', timer: ReturnType<typeof setTimeout> | undefined, dirty = false, disposed = false;
  const flush = () => {
    if (disposed) return;
    dirty = false;
    const snapshot = client.getSnapshot();
    const cards = snapshot.connection === 'open' && cardsSettled(snapshot.state) ? Object.values(snapshot.state.cards) : [];
    const menu = deriveTrayMenu(cards, needsYou);
    const key = JSON.stringify(menu);
    if (key !== sent) { bridge.setTrayMenu!(menu); sent = key; }
    timer = setTimeout(() => { timer = undefined; if (dirty) flush(); }, 1500);
  };
  const schedule = () => { dirty = true; if (!timer) { timer = setTimeout(flush, 0); } };
  // The action listener is registered before the first payload tells main that this renderer is ready.
  const offAction = bridge.onTrayAction(action => routeTrayAction(action, ui, client));
  const offBadge = watchNotificationBadge(count => { needsYou = count; schedule(); });
  const offCards = client.watchCards(schedule);
  return () => { disposed = true; if (timer) clearTimeout(timer); offCards(); offBadge(); offAction(); };
}
