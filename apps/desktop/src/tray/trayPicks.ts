// Port of apps/desktop/src/tray/trayPicks.ts:1-38 @ 916b5ccc1b2.
export interface TrayActionRenderer<A> {
  readonly isDestroyed: () => boolean;
  readonly send: (channel: string, action: A) => void;
}

// Publishing a menu proves that the renderer has already subscribed to tray actions.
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

// An emergency stop must neither steal focus nor replay when a window opens later.
export function trayActionActivatesWindow<A extends { readonly kind: string }>(action: A): boolean {
  return action.kind !== 'stop-all-computer-use';
}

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
