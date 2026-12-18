import { useSyncExternalStore } from "react";

/**
 * Maximum guard bound for Frame-0 Home layout before hiding the native splash screen.
 * Keeps cached-shell startup strictly under 100ms without waiting on 30-way SQLite reads.
 */
export const FRAME_ZERO_SPLASH_GUARD_MS = 80;

/**
 * Whether the launch splash still waits for Home's list. A list holds the splash briefly while
 * it lays out synchronous Frame-0 cached rows.
 */
export function createLaunchSplashHomeRows() {
  let holds = 0;
  let settled = false;
  const listeners = new Set<() => void>();
  const pending = () => !settled && holds > 0;
  const change = (apply: () => void) => {
    const before = pending();
    apply();
    if (pending() !== before) for (const listener of listeners) listener();
  };
  return {
    pending,
    /**
     * A Home list has rows that are not laid out yet. Call the returned release when it no
     * longer has them or unmounts; rows that come later can hold again.
     */
    hold: () => {
      let held = true;
      change(() => {
        holds += 1;
      });
      return () => {
        if (!held) return;
        held = false;
        change(() => {
          holds -= 1;
        });
      };
    },
    /**
     * The rows are laid out, the launch opened another route, or the splash is gone. It is
     * final: lists that mount after the launch must not hold anything.
     */
    settle: () =>
      change(() => {
        settled = true;
      }),
    subscribe: (onChange: () => void) => {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
    listenerCount: () => listeners.size,
    reset: () => {
      holds = 0;
      settled = false;
    },
  };
}

const homeRows = createLaunchSplashHomeRows();

export const holdLaunchSplashForHomeRows = homeRows.hold;
export const settleLaunchSplashHomeRows = homeRows.settle;
export const launchSplashHomeRowsPending = homeRows.pending;

export function getLaunchSplashHomeRowsListenerCountForTests(): number {
  return homeRows.listenerCount();
}

export function resetLaunchSplashHomeRowsForTests(): void {
  homeRows.reset();
}

export function useLaunchSplashHomeRowsPending(): boolean {
  return useSyncExternalStore(homeRows.subscribe, homeRows.pending);
}

/**
 * Whether the native splash can hide: immediately once either full appearance preferences or
 * the synchronous hot-shell boot mirror is ready (never blocking on full Runtime.layer/DB/Relay
 * or exceeding FRAME_ZERO_SPLASH_GUARD_MS).
 */
export function splashCanHide(input: {
  readonly preferencesReady: boolean;
  readonly bootAppearanceReady?: boolean;
  readonly hotShellReady?: boolean;
  readonly homeRowsPending: boolean;
  readonly waitEnded?: boolean;
}): boolean {
  const appearanceReady = input.preferencesReady || input.bootAppearanceReady === true;
  if (!appearanceReady && !input.waitEnded) return false;
  if (input.hotShellReady === false && !input.waitEnded) return false;
  return Boolean(input.waitEnded) || !input.homeRowsPending;
}
