// Port of apps/desktop/src/tray/trayPicks.ts:1-38 @ 916b5ccc1b2.
export interface TrayActionRenderer<A> {
  readonly isDestroyed: () => boolean;
  readonly send: (channel: string, action: A) => void;
}

/**
 * Holds the latest tray action until a renderer that listens for it is known. A renderer counts
 * once it publishes a menu, which it does only after subscribing.
 */
export function createTrayPicks<A, R extends TrayActionRenderer<A>>(channel: string, onGone: (fallback: R | null) => void = () => {}) {
  let renderer: R | null = null;
  const publishers = new Set<R>();
  let pending: A | null = null;
  const deliver = () => {
    if (pending === null || renderer === null || renderer.isDestroyed()) return;
    renderer.send(channel, pending);
    pending = null;
  };
  return {
    pick: (action: A) => {
      pending = action;
      deliver();
    },
    /** Delivers now to the listening renderer; returns false when no live renderer is listening. */
    send: (action: A): boolean => {
      if (renderer === null || renderer.isDestroyed()) return false;
      renderer.send(channel, action);
      return true;
    },
    listening: (next: R) => {
      publishers.delete(next);
      publishers.add(next);
      renderer = next;
      deliver();
    },
    /** Returns whether `gone` was the listening renderer. */
    gone: (gone: R) => {
      publishers.delete(gone);
      if (renderer !== gone) return false;
      renderer = [...publishers].at(-1) ?? null;
      onGone(renderer);
      return true;
    },
    isListening: (candidate: R) => renderer === candidate,
  };
}

export interface TrayActionDispatcher<A> {
  readonly pick: (action: A) => void;
  readonly send: (action: A) => boolean;
}

/**
 * Whether a tray action navigates/focuses the desktop window.
 * Passive/background actions like `stop-all-computer-use` must never steal window focus or
 * queue for stale replay after a window later opens.
 */
export function trayActionActivatesWindow<A extends { readonly kind: string }>(action: A): boolean {
  return action.kind !== 'stop-all-computer-use';
}

/**
 * Routes a tray action through `picks`: navigational actions reveal/create the window and queue
 * via `pick`, while passive actions like `stop-all-computer-use` deliver immediately via `send`
 * without activating or stealing focus from other apps. When no live renderer is listening
 * (e.g. main window closed/destroyed), `onUndeliveredPassive` runs directly in the main process
 * so emergency stops are never silently dropped.
 */
export function dispatchTrayAction<A extends { readonly kind: string }>(
  action: A,
  picks: TrayActionDispatcher<A>,
  activateWindow: () => void,
  onUndeliveredPassive?: (action: A) => void,
): boolean {
  if (trayActionActivatesWindow(action)) {
    activateWindow();
    picks.pick(action);
    return true;
  }
  const delivered = picks.send(action);
  if (!delivered && onUndeliveredPassive) {
    onUndeliveredPassive(action);
    return true;
  }
  return delivered;
}
