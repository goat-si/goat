export interface BackgroundThrottlingWebContentsLike {
  isDestroyed?(): boolean;
  setBackgroundThrottling(allowed: boolean): void;
  getBackgroundThrottling?(): boolean;
}

export interface BackgroundThrottlingWindowLike {
  isDestroyed(): boolean;
  readonly webContents: BackgroundThrottlingWebContentsLike;
  once?(event: "closed", listener: () => void): unknown;
}

export interface BackgroundThrottlingAttachOptions {
  /** Automatically detach when the window emits "closed" (default: true). */
  readonly observeClose?: boolean;
}

export interface BackgroundThrottlingControllerOptions {
  /** Number of additional retries when restoring background throttling to true (default: 2). */
  readonly restoreRetries?: number;
  readonly log?: (line: string) => void;
}

export interface BackgroundThrottlingController {
  /**
   * Registers a window to be managed by this controller.
   * When no unthrottle holds are active, ensures background throttling stays enabled.
   * When holds are active, disables background throttling for the attached window.
   */
  attachWindow(window: BackgroundThrottlingWindowLike, options?: BackgroundThrottlingAttachOptions): void;
  /** Stops tracking a window (automatically invoked if the window emits "closed"). */
  detachWindow(window: BackgroundThrottlingWindowLike): void;
  /**
   * Acquires an unthrottle hold (disabling background throttling on attached windows)
   * until the returned idempotent release callback is called.
   * Throws and rolls back if disabling background throttling fails synchronously.
   */
  acquire(reason: string): () => void;
  /**
   * Synchronizes a window's background throttling flag to match current active holds
   * (e.g., on window reveal so revealing never overrides an active capture/recording hold).
   */
  reconcile(window: BackgroundThrottlingWindowLike): void;
  /** Releases all active holds and restores background throttling on attached windows. */
  releaseAll(): void;
  /** True while at least one unthrottle hold is active. */
  isUnthrottled(): boolean;
  /** Count of currently active unthrottle holds. */
  activeHoldCount(): number;
  /** Snapshot of active hold reasons (diagnostic/test helper). */
  activeHoldReasons(): readonly string[];
}

function isWindowLive(window: BackgroundThrottlingWindowLike): boolean {
  try {
    if (window.isDestroyed()) return false;
    return window.webContents.isDestroyed?.() !== true;
  } catch {
    return false;
  }
}

function applyThrottling(
  window: BackgroundThrottlingWindowLike,
  allowed: boolean,
  retries: number,
  log?: (line: string) => void,
): void {
  if (!isWindowLive(window)) return;
  for (let attempt = 0; ; attempt += 1) {
    try {
      window.webContents.setBackgroundThrottling(allowed);
      return;
    } catch (error) {
      if (attempt >= retries) {
        if (allowed) {
          log?.(`background throttling restore failed: ${String(error)}`);
          return;
        }
        throw error;
      }
    }
  }
}

/**
 * Coordinates Electron BrowserWindow `backgroundThrottling` so windows stay throttled by default
 * and only disable throttling while an explicit frame capture / recording hold is active.
 */
export function createBackgroundThrottlingController(
  options: BackgroundThrottlingControllerOptions = {},
): BackgroundThrottlingController {
  const restoreRetries = Math.max(0, options.restoreRetries ?? 2);
  const log = options.log;
  const windows = new Set<BackgroundThrottlingWindowLike>();
  const holds = new Map<symbol, string>();

  const pruneDestroyedWindows = (): BackgroundThrottlingWindowLike[] => {
    const live: BackgroundThrottlingWindowLike[] = [];
    for (const win of [...windows]) {
      if (!isWindowLive(win)) {
        windows.delete(win);
        continue;
      }
      live.push(win);
    }
    return live;
  };

  const applyToAll = (allowed: boolean): void => {
    const live = pruneDestroyedWindows();
    const retries = allowed ? restoreRetries : 0;
    const applied: BackgroundThrottlingWindowLike[] = [];
    for (const win of live) {
      try {
        applyThrottling(win, allowed, retries, log);
        applied.push(win);
      } catch (error) {
        // Roll back any windows already flipped to unthrottled if another window failed.
        if (!allowed) {
          for (const prev of applied) {
            applyThrottling(prev, true, restoreRetries, log);
          }
        }
        throw error;
      }
    }
  };

  const detachWindow = (window: BackgroundThrottlingWindowLike): void => {
    windows.delete(window);
  };

  const attachWindow = (
    window: BackgroundThrottlingWindowLike,
    attachOptions?: BackgroundThrottlingAttachOptions,
  ): void => {
    if (!isWindowLive(window)) return;
    const isNew = !windows.has(window);
    windows.add(window);
    if (isNew && attachOptions?.observeClose !== false && typeof window.once === "function") {
      window.once("closed", () => {
        windows.delete(window);
      });
    }
    if (holds.size > 0) {
      applyThrottling(window, false, 0, log);
    } else if (
      typeof window.webContents.getBackgroundThrottling === "function" &&
      !window.webContents.getBackgroundThrottling()
    ) {
      applyThrottling(window, true, restoreRetries, log);
    }
  };

  const reconcile = (window: BackgroundThrottlingWindowLike): void => {
    if (!isWindowLive(window)) {
      windows.delete(window);
      return;
    }
    const desiredAllowed = holds.size === 0;
    const current =
      typeof window.webContents.getBackgroundThrottling === "function"
        ? window.webContents.getBackgroundThrottling()
        : undefined;
    if (current === desiredAllowed) return;
    try {
      applyThrottling(window, desiredAllowed, desiredAllowed ? restoreRetries : 0, log);
    } catch (error) {
      log?.(`background throttling reconcile failed: ${String(error)}`);
    }
  };

  const acquire = (reason: string): (() => void) => {
    const token = Symbol(reason);
    const wasEmpty = holds.size === 0;
    holds.set(token, reason);
    if (wasEmpty) {
      try {
        applyToAll(false);
      } catch (error) {
        holds.delete(token);
        throw error;
      }
    }
    let released = false;
    return () => {
      if (released) return;
      released = true;
      if (!holds.delete(token)) return;
      if (holds.size === 0) {
        applyToAll(true);
      }
    };
  };

  const releaseAll = (): void => {
    if (holds.size === 0) return;
    holds.clear();
    applyToAll(true);
  };

  return {
    attachWindow,
    detachWindow,
    acquire,
    reconcile,
    releaseAll,
    isUnthrottled: () => holds.size > 0,
    activeHoldCount: () => holds.size,
    activeHoldReasons: () => [...holds.values()],
  };
}
