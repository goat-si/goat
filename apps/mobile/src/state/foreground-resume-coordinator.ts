export type ForegroundResumePhase = "urgent" | "afterPaint" | "deferred";
export type ForegroundLeaveReason = "inactive" | "background" | "blur";

type Listener = () => void;
type LeaveListener = (reason: ForegroundLeaveReason, firstLeave: boolean) => void;

interface LeaveEntry {
  readonly listener: LeaveListener;
  readonly includeBackgroundAfterLeave: boolean;
}

export interface CoordinatorAppStateLike {
  readonly currentState?: string | null | undefined;
  addEventListener?: (
    event: "change" | "blur" | "focus",
    listener: (state?: string) => void,
  ) => { remove(): void } | undefined;
}

export interface CoordinatorScheduler {
  readonly requestFrame: (callback: () => void) => () => void;
  readonly requestIdle: (callback: () => void) => () => void;
}

export interface ForegroundResumeCoordinatorOptions {
  readonly appState?: CoordinatorAppStateLike | undefined;
  readonly platformOS?: string | undefined;
  readonly scheduler?: CoordinatorScheduler | undefined;
}

/** Bounded safety fallback so an afterPaint rAF never stalls indefinitely on a headless/paused runtime. */
export const AFTER_PAINT_FALLBACK_MS = 100;
/** Bounded idle timeout so deferred resume work and continuous animations can never starve under continuous traffic. */
export const DEFERRED_IDLE_TIMEOUT_MS = 600;
/** Node/jsdom fallback delay when `requestIdleCallback` is unavailable. */
export const DEFERRED_FALLBACK_MS = 64;

function defaultScheduler(): CoordinatorScheduler {
  return {
    requestFrame(callback) {
      let fired = false;
      let frameId: number | null = null;
      let timerId: ReturnType<typeof setTimeout> | null = null;
      const run = () => {
        if (fired) return;
        fired = true;
        if (frameId !== null && typeof globalThis.cancelAnimationFrame === "function") {
          globalThis.cancelAnimationFrame(frameId);
          frameId = null;
        }
        if (timerId !== null) {
          clearTimeout(timerId);
          timerId = null;
        }
        callback();
      };
      if (typeof globalThis.requestAnimationFrame === "function") {
        frameId = globalThis.requestAnimationFrame(run);
        timerId = setTimeout(run, AFTER_PAINT_FALLBACK_MS);
      } else {
        timerId = setTimeout(run, 0);
      }
      return () => {
        fired = true;
        if (frameId !== null && typeof globalThis.cancelAnimationFrame === "function") {
          globalThis.cancelAnimationFrame(frameId);
          frameId = null;
        }
        if (timerId !== null) {
          clearTimeout(timerId);
          timerId = null;
        }
      };
    },
    requestIdle(callback) {
      let fired = false;
      let idleId: number | null = null;
      let timerId: ReturnType<typeof setTimeout> | null = null;
      const run = () => {
        if (fired) return;
        fired = true;
        if (idleId !== null && typeof globalThis.cancelIdleCallback === "function") {
          globalThis.cancelIdleCallback(idleId);
          idleId = null;
        }
        if (timerId !== null) {
          clearTimeout(timerId);
          timerId = null;
        }
        callback();
      };
      if (typeof globalThis.requestIdleCallback === "function") {
        idleId = globalThis.requestIdleCallback(run, { timeout: DEFERRED_IDLE_TIMEOUT_MS });
        timerId = setTimeout(run, DEFERRED_IDLE_TIMEOUT_MS + 50);
      } else {
        timerId = setTimeout(run, DEFERRED_FALLBACK_MS);
      }
      return () => {
        fired = true;
        if (idleId !== null && typeof globalThis.cancelIdleCallback === "function") {
          globalThis.cancelIdleCallback(idleId);
          idleId = null;
        }
        if (timerId !== null) {
          clearTimeout(timerId);
          timerId = null;
        }
      };
    },
  };
}

function invokeSafely(listeners: Iterable<Listener>): void {
  for (const listener of [...listeners]) {
    try {
      listener();
    } catch (error) {
      console.warn("[foreground-resume-coordinator] listener threw", error);
    }
  }
}

export interface ForegroundResumeCoordinator {
  /**
   * Attaches the native `AppState` source (idempotent across calls with the same `appState`).
   * Keeps this module free of static `react-native` imports so Node-only state tests never load RN.
   */
  attach(appState: CoordinatorAppStateLike | undefined, platformOS?: string): void;
  install(appState?: CoordinatorAppStateLike, platformOS?: string): () => void;
  dispose(): void;
  /** True when `candidate` is the exact `AppState` currently managed by this coordinator. */
  isManagedAppState(candidate: unknown): boolean;
  /** Monotonic counter incremented on dispose() so module bridges re-attach cleanly in tests. */
  lifecycleEpoch(): number;
  /** True while the app is strictly in AppState "background". */
  isBackgrounded(): boolean;
  /** True while backgrounded OR during Frame 0 of warm resume before afterPaint commits. */
  isBackgroundRenderPaused(): boolean;
  /** True while backgrounded OR while a warm resume is still settling its catch-up phases. */
  isForegroundResumeSettling(): boolean;
  /** Subscribe to leave-foreground transitions (deduplicated per leave cycle by default). */
  subscribeLeave(
    listener: LeaveListener,
    options?: { readonly includeBackgroundAfterLeave?: boolean },
  ): () => void;
  /** Subscribe to real AppState "background" transitions. */
  subscribeBackground(listener: Listener): () => void;
  /** Subscribe to prioritized warm-resume phases when returning to "active". */
  subscribeResume(phase: ForegroundResumePhase, listener: Listener): () => void;
  /** Subscribe to changes in `isBackgroundRenderPaused()`. */
  subscribeBackgroundRenderPaused(listener: Listener): () => void;
  /** Subscribe to changes in `isForegroundResumeSettling()`. */
  subscribeResumeSettling(listener: Listener): () => void;
  /** Test helper: returns how many native AppState subscriptions this coordinator currently holds. */
  nativeSubscriptionCount(): number;
}

/**
 * Pure-JS lifecycle coordinator that consolidates scattered `AppState.addEventListener("change")`
 * listeners into ONE native subscription:
 * - Fires `leave` once per leave cycle on first `inactive`/`blur`/`background` (swipe-kill safe).
 * - Distinguishes real `"background"` from transient `"inactive"` / Android `"blur"` so system
 *   prompts or Control Center pause in-flight timers without cancelling a pending resume.
 * - Sequences warm resume into `urgent` (frame 0) -> `afterPaint` (rAF + bounded fallback) ->
 *   `deferred` (`requestIdleCallback` with bounded timeout), cancelling stale timers on re-background.
 */
export function createForegroundResumeCoordinator(
  options?: ForegroundResumeCoordinatorOptions,
): ForegroundResumeCoordinator {
  let configuredAppState: CoordinatorAppStateLike | undefined = options?.appState;
  let configuredPlatformOS: string | undefined = options?.platformOS;
  const scheduler = options?.scheduler ?? defaultScheduler();

  const leaveEntries = new Set<LeaveEntry>();
  const backgroundListeners = new Set<Listener>();
  const resumeListeners: Record<ForegroundResumePhase, Set<Listener>> = {
    urgent: new Set(),
    afterPaint: new Set(),
    deferred: new Set(),
  };
  const renderPausedListeners = new Set<Listener>();
  const settlingListeners = new Set<Listener>();

  let nativeSubs: Array<{ remove(): void } | undefined> = [];
  let explicitInstallCount = 0;

  let inBackground = false;
  let wasBackgrounded = false;
  let leaveFired = false;
  let awaitingAfterPaint = false;
  let awaitingDeferred = false;
  let resumeSettled = true;
  let cancelAfterPaint: (() => void) | null = null;
  let cancelDeferred: (() => void) | null = null;
  let generation = 0;
  let epoch = 0;

  const readCurrentState = (): string => {
    const state = configuredAppState?.currentState;
    return typeof state === "string" ? state : "active";
  };

  const syncInitialState = () => {
    const current = readCurrentState();
    inBackground = current === "background";
    wasBackgrounded = inBackground;
    leaveFired = current === "inactive" || current === "background";
    awaitingAfterPaint = false;
    awaitingDeferred = false;
    resumeSettled = !inBackground;
  };

  const clearTimers = () => {
    if (cancelAfterPaint !== null) {
      const cancel = cancelAfterPaint;
      cancelAfterPaint = null;
      cancel();
    }
    if (cancelDeferred !== null) {
      const cancel = cancelDeferred;
      cancelDeferred = null;
      cancel();
    }
  };

  const isRenderPausedNow = () =>
    nativeSubs.length === 0 ? readCurrentState() === "background" : inBackground || awaitingAfterPaint;
  const isSettlingNow = () =>
    nativeSubs.length === 0 ? readCurrentState() === "background" : inBackground || !resumeSettled;

  const notifyFlagsIfChanged = (prevRenderPaused: boolean, prevSettling: boolean) => {
    if (isRenderPausedNow() !== prevRenderPaused) {
      invokeSafely(renderPausedListeners);
    }
    if (isSettlingNow() !== prevSettling) {
      invokeSafely(settlingListeners);
    }
  };

  const scheduleDeferredPhase = (expectedGeneration: number) => {
    if (cancelDeferred !== null) return;
    awaitingDeferred = true;
    cancelDeferred = scheduler.requestIdle(() => {
      cancelDeferred = null;
      if (generation !== expectedGeneration || inBackground) return;
      const prevRenderPaused = isRenderPausedNow();
      const prevSettling = isSettlingNow();
      awaitingDeferred = false;
      resumeSettled = true;
      notifyFlagsIfChanged(prevRenderPaused, prevSettling);
      invokeSafely(resumeListeners.deferred);
    });
  };

  const scheduleAfterPaintPhase = (expectedGeneration: number) => {
    if (cancelAfterPaint !== null) return;
    awaitingAfterPaint = true;
    cancelAfterPaint = scheduler.requestFrame(() => {
      cancelAfterPaint = null;
      if (generation !== expectedGeneration || inBackground) return;
      const prevRenderPaused = isRenderPausedNow();
      const prevSettling = isSettlingNow();
      awaitingAfterPaint = false;
      notifyFlagsIfChanged(prevRenderPaused, prevSettling);
      invokeSafely(resumeListeners.afterPaint);
      if (generation === expectedGeneration && !inBackground && awaitingDeferred) {
        scheduleDeferredPhase(expectedGeneration);
      }
    });
  };

  const fireLeave = (reason: ForegroundLeaveReason) => {
    const firstLeave = !leaveFired;
    leaveFired = true;
    for (const entry of [...leaveEntries]) {
      if (!firstLeave && !(reason === "background" && entry.includeBackgroundAfterLeave)) {
        continue;
      }
      try {
        entry.listener(reason, firstLeave);
      } catch (error) {
        console.warn("[foreground-resume-coordinator] leave listener threw", error);
      }
    }
  };

  const handleStateChange = (nextState: string | undefined) => {
    if (nextState === "background") {
      const prevRenderPaused = isRenderPausedNow();
      const prevSettling = isSettlingNow();
      generation += 1;
      clearTimers();
      const enteringBackground = !inBackground;
      inBackground = true;
      wasBackgrounded = true;
      awaitingAfterPaint = false;
      awaitingDeferred = false;
      resumeSettled = false;
      notifyFlagsIfChanged(prevRenderPaused, prevSettling);
      if (enteringBackground) {
        invokeSafely(backgroundListeners);
      }
      fireLeave("background");
      return;
    }

    if (nextState === "inactive") {
      // Transient system overlay (Control Center, Face ID, app switcher): pause in-flight timers
      // without erasing pending resume work, and flush drafts once on first leave.
      clearTimers();
      fireLeave("inactive");
      return;
    }

    if (nextState === "active") {
      const prevRenderPaused = isRenderPausedNow();
      const prevSettling = isSettlingNow();
      leaveFired = false;

      if (wasBackgrounded || inBackground) {
        inBackground = false;
        wasBackgrounded = false;
        generation += 1;
        const currentGen = generation;
        clearTimers();
        awaitingAfterPaint = true;
        awaitingDeferred = true;
        resumeSettled = false;
        notifyFlagsIfChanged(prevRenderPaused, prevSettling);
        invokeSafely(resumeListeners.urgent);
        if (generation === currentGen && !inBackground) {
          scheduleAfterPaintPhase(currentGen);
        }
        return;
      }

      // Returned from transient "inactive" / Android "blur" without backgrounding: resume any
      // paused in-flight phase, otherwise do not fire a warm-resume storm.
      if (awaitingAfterPaint) {
        scheduleAfterPaintPhase(generation);
      } else if (awaitingDeferred) {
        scheduleDeferredPhase(generation);
      }
    }
  };

  const handleAndroidBlur = () => {
    // Android split-screen / multi-window / DeX can emit "blur" while the window stays visible
    // and never emit a matching "focus" while another window holds input focus. Flush drafts on
    // blur without cancelling bounded afterPaint/deferred timers so visible screens never wedge.
    fireLeave("blur");
  };

  const handleAndroidFocus = () => {
    if (inBackground) return;
    leaveFired = false;
    if (awaitingAfterPaint) {
      scheduleAfterPaintPhase(generation);
    } else if (awaitingDeferred) {
      scheduleDeferredPhase(generation);
    }
  };

  const hasSubscribers = () =>
    leaveEntries.size > 0 ||
    backgroundListeners.size > 0 ||
    resumeListeners.urgent.size > 0 ||
    resumeListeners.afterPaint.size > 0 ||
    resumeListeners.deferred.size > 0 ||
    renderPausedListeners.size > 0 ||
    settlingListeners.size > 0;

  const ensureAttached = () => {
    if (nativeSubs.length > 0) return;
    const appState = configuredAppState;
    if (typeof appState?.addEventListener !== "function") return;
    syncInitialState();
    const subs: Array<{ remove(): void } | undefined> = [
      appState.addEventListener("change", handleStateChange),
    ];
    if (configuredPlatformOS === "android") {
      subs.push(
        appState.addEventListener("blur", handleAndroidBlur),
        appState.addEventListener("focus", handleAndroidFocus),
      );
    }
    nativeSubs = subs;
  };

  const detachIfUnused = () => {
    if (explicitInstallCount > 0 || hasSubscribers() || nativeSubs.length === 0) return;
    clearTimers();
    for (const sub of nativeSubs) sub?.remove();
    nativeSubs = [];
    syncInitialState();
  };

  syncInitialState();

  return {
    attach(appState, platformOS) {
      if (appState === undefined) return;
      const prevRenderPaused = isRenderPausedNow();
      const prevSettling = isSettlingNow();
      const changed =
        configuredAppState !== appState ||
        (platformOS !== undefined && configuredPlatformOS !== platformOS);
      if (changed && nativeSubs.length > 0) {
        clearTimers();
        for (const sub of nativeSubs) sub?.remove();
        nativeSubs = [];
      }
      configuredAppState = appState;
      if (platformOS !== undefined) configuredPlatformOS = platformOS;
      if (explicitInstallCount > 0 || hasSubscribers()) {
        ensureAttached();
      } else {
        syncInitialState();
      }
      notifyFlagsIfChanged(prevRenderPaused, prevSettling);
    },
    install(appState, platformOS) {
      if (appState !== undefined) {
        this.attach(appState, platformOS);
      }
      explicitInstallCount += 1;
      ensureAttached();
      let disposed = false;
      return () => {
        if (disposed) return;
        disposed = true;
        explicitInstallCount = Math.max(0, explicitInstallCount - 1);
        detachIfUnused();
      };
    },
    dispose() {
      epoch += 1;
      explicitInstallCount = 0;
      clearTimers();
      for (const sub of nativeSubs) sub?.remove();
      nativeSubs = [];
      leaveEntries.clear();
      backgroundListeners.clear();
      resumeListeners.urgent.clear();
      resumeListeners.afterPaint.clear();
      resumeListeners.deferred.clear();
      renderPausedListeners.clear();
      settlingListeners.clear();
      generation += 1;
      syncInitialState();
    },
    isManagedAppState(candidate) {
      return configuredAppState !== undefined && candidate === configuredAppState;
    },
    lifecycleEpoch() {
      return epoch;
    },
    isBackgrounded() {
      return nativeSubs.length === 0 ? readCurrentState() === "background" : inBackground;
    },
    isBackgroundRenderPaused() {
      return isRenderPausedNow();
    },
    isForegroundResumeSettling() {
      return isSettlingNow();
    },
    subscribeLeave(listener, subOptions) {
      const entry: LeaveEntry = {
        listener,
        includeBackgroundAfterLeave: subOptions?.includeBackgroundAfterLeave === true,
      };
      leaveEntries.add(entry);
      ensureAttached();
      return () => {
        leaveEntries.delete(entry);
        detachIfUnused();
      };
    },
    subscribeBackground(listener) {
      backgroundListeners.add(listener);
      ensureAttached();
      return () => {
        backgroundListeners.delete(listener);
        detachIfUnused();
      };
    },
    subscribeResume(phase, listener) {
      resumeListeners[phase].add(listener);
      ensureAttached();
      return () => {
        resumeListeners[phase].delete(listener);
        detachIfUnused();
      };
    },
    subscribeBackgroundRenderPaused(listener) {
      renderPausedListeners.add(listener);
      ensureAttached();
      return () => {
        renderPausedListeners.delete(listener);
        detachIfUnused();
      };
    },
    subscribeResumeSettling(listener) {
      settlingListeners.add(listener);
      ensureAttached();
      return () => {
        settlingListeners.delete(listener);
        detachIfUnused();
      };
    },
    nativeSubscriptionCount() {
      return nativeSubs.length;
    },
  };
}

export const foregroundResumeCoordinator = createForegroundResumeCoordinator();

/** Installed once in App.tsx so all owned-scope AppState consumers share one native subscription. */
export function installForegroundResumeCoordinator(
  appState: CoordinatorAppStateLike,
  platformOS?: string,
): () => void {
  return foregroundResumeCoordinator.install(appState, platformOS);
}

/** Lazy attachment for RN modules used in standalone tests that do not mount App.tsx. */
export function attachForegroundResumeAppState(
  appState: CoordinatorAppStateLike | undefined,
  platformOS?: string,
): void {
  foregroundResumeCoordinator.attach(appState, platformOS);
}

export function resetForegroundResumeCoordinatorForTests(): void {
  foregroundResumeCoordinator.dispose();
}
