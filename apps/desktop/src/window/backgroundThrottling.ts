export interface BackgroundThrottlingWebContentsLike {
  isDestroyed?(): boolean;
  setBackgroundThrottling(allowed: boolean): void;
  getBackgroundThrottling?(): boolean;
}

/**
 * Why a web contents must keep running at full speed while it is hidden or covered: a frame capture or recording of the
 * built-in browser, open thread popout windows (the main window keeps the host stream, notifications and the dock-back
 * target live behind them), a live phone view, or a computer-use stage.
 */
export type BackgroundThrottleReason = "frame-capture" | "thread-popouts" | "phone-live-view" | "cua-stage";

const heldReasons = new WeakMap<BackgroundThrottlingWebContentsLike, Set<BackgroundThrottleReason>>();

function contentsDestroyed(contents: BackgroundThrottlingWebContentsLike): boolean {
  try {
    return contents.isDestroyed?.() === true;
  } catch {
    return true;
  }
}

/**
 * The single writer of a web contents' background throttling. Each reason holds throttling off on its own; the contents
 * is throttled again only once no reason holds it, so ending a screencast never throttles a window that open popouts or
 * a live phone view still need. Destroyed contents are left alone. A hold whose unthrottle call throws is rolled back
 * and the error rethrown; a release drops its reason before the call, so a failed restore can be retried as is.
 */
export function holdBackgroundThrottlingOff(
  contents: BackgroundThrottlingWebContentsLike,
  reason: BackgroundThrottleReason,
  held: boolean,
): void {
  if (contentsDestroyed(contents)) {
    heldReasons.delete(contents);
    return;
  }
  let reasons = heldReasons.get(contents);
  if (held) {
    if (reasons === undefined) {
      reasons = new Set();
      heldReasons.set(contents, reasons);
    }
    const added = !reasons.has(reason);
    reasons.add(reason);
    try {
      contents.setBackgroundThrottling(false);
    } catch (error) {
      if (added) reasons.delete(reason);
      if (reasons.size === 0) heldReasons.delete(contents);
      throw error;
    }
    return;
  }
  if (reasons !== undefined) {
    reasons.delete(reason);
    if (reasons.size === 0) heldReasons.delete(contents);
  }
  contents.setBackgroundThrottling((reasons?.size ?? 0) === 0);
}

/** The reasons holding throttling off on the contents, in the order they were first held. */
export function backgroundThrottlingHoldReasons(
  contents: BackgroundThrottlingWebContentsLike,
): readonly BackgroundThrottleReason[] {
  return [...(heldReasons.get(contents) ?? [])];
}

/**
 * Drops a reason without touching the flag, for a hold whose contents another owner keeps awake now (a browser tab
 * that must stay awake after its capture ended: preview/TabLife.ts owns that flag). The next hold or release by any
 * reason then starts from the reasons that are really left.
 */
export function forgetBackgroundThrottlingHold(contents: BackgroundThrottlingWebContentsLike, reason: BackgroundThrottleReason): void {
  const reasons = heldReasons.get(contents);
  if (reasons === undefined) return;
  reasons.delete(reason);
  if (reasons.size === 0) heldReasons.delete(contents);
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
  /** The reason every hold of this controller counts under on its windows (default: "frame-capture"). */
  readonly reason?: BackgroundThrottleReason;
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
  reason: BackgroundThrottleReason,
  log?: (line: string) => void,
): void {
  if (!isWindowLive(window)) return;
  for (let attempt = 0; ; attempt += 1) {
    try {
      holdBackgroundThrottlingOff(window.webContents, reason, !allowed);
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
 * Its holds count as one reason (holdBackgroundThrottlingOff) on each window: releasing the last of them throttles a
 * window again only when no other reason (thread popouts, a live phone view) still holds it.
 */
export function createBackgroundThrottlingController(
  options: BackgroundThrottlingControllerOptions = {},
): BackgroundThrottlingController {
  const restoreRetries = Math.max(0, options.restoreRetries ?? 2);
  const log = options.log;
  const reason = options.reason ?? "frame-capture";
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
        applyThrottling(win, allowed, retries, reason, log);
        applied.push(win);
      } catch (error) {
        // Roll back any windows already flipped to unthrottled if another window failed.
        if (!allowed) {
          for (const prev of applied) {
            applyThrottling(prev, true, restoreRetries, reason, log);
          }
        }
        throw error;
      }
    }
  };

  const detachWindow = (window: BackgroundThrottlingWindowLike): void => {
    if (!windows.delete(window) || holds.size === 0) return;
    // A live window leaving the controller drops this controller's reason, so no hold outlives its owner.
    applyThrottling(window, true, restoreRetries, reason, log);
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
      applyThrottling(window, false, 0, reason, log);
    } else if (
      typeof window.webContents.getBackgroundThrottling === "function" &&
      !window.webContents.getBackgroundThrottling()
    ) {
      applyThrottling(window, true, restoreRetries, reason, log);
    }
  };

  const reconcile = (window: BackgroundThrottlingWindowLike): void => {
    if (!isWindowLive(window)) {
      windows.delete(window);
      return;
    }
    // A window this controller never attached (a thread popout revealed by its page) keeps its own reasons.
    if (!windows.has(window)) return;
    const held = holds.size > 0;
    const reasons = backgroundThrottlingHoldReasons(window.webContents);
    const inSync = reasons.includes(reason) === held;
    // Another reason (thread popouts, a live phone view) keeps the window unthrottled after this controller lets go.
    const desiredAllowed = !held && reasons.every((other) => other === reason);
    const current =
      typeof window.webContents.getBackgroundThrottling === "function"
        ? window.webContents.getBackgroundThrottling()
        : undefined;
    if (inSync && current === desiredAllowed) return;
    try {
      applyThrottling(window, !held, held ? 0 : restoreRetries, reason, log);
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
