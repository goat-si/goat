import * as React from "react";
import * as ReactNative from "react-native";

import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
  type CoordinatorAppStateLike,
} from "../../state/foreground-resume-coordinator";

export const MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL = 2;
export const MAX_ACTIVE_MOBILE_WEBVIEWS_MEMORY_WARNING = 1;
export const MAX_ACTIVE_MOBILE_WEBVIEWS_BACKGROUND = 0;
export const MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS = 120;

const MAX_CACHED_WIDGET_HEIGHTS = 512;
const BRIDGE_SECRET_HEX_LENGTH = 32;

export function generateBridgeSecret(): string {
  const bytes = new Uint8Array(16);
  if (typeof globalThis.crypto?.getRandomValues === "function") {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = Math.floor(Math.random() * 256);
    }
  }
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return hex.slice(0, BRIDGE_SECRET_HEX_LENGTH);
}

export interface MobileWidgetVisibility {
  readonly visible: boolean;
  readonly sizeVisible: number;
}

/**
 * Quantizes raw per-pixel viewability measurements into 3 coarse buckets
 * (`0` = offscreen, `1` = partially visible, `2` = >=50% visible) so continuous
 * thread scrolling never triggers per-pixel React state updates or LRU thrashing.
 */
export function quantizeMobileWidgetVisibilityBucket(
  sizeVisible: number,
  itemSize?: number | undefined,
): 0 | 1 | 2 {
  if (!Number.isFinite(sizeVisible) || sizeVisible <= 0) return 0;
  const halfThreshold =
    typeof itemSize === "number" && Number.isFinite(itemSize) && itemSize > 0
      ? itemSize * 0.5
      : 120;
  return sizeVisible >= halfThreshold ? 2 : 1;
}

function readOptionalExport<T, K extends keyof T>(mod: T, key: K): T[K] | undefined {
  try {
    return mod[key];
  } catch {
    return undefined;
  }
}

/**
 * Provided by ThreadFeed rows via LegendList `useViewabilityAmount`.
 * `null` means rendered outside a virtualized feed (e.g. standalone preview or unit test),
 * where callers treat visibility as true unless explicitly overridden.
 */
const createContextFn = readOptionalExport(React, "createContext");
export const ThreadWidgetVisibilityContext: React.Context<MobileWidgetVisibility | null> =
  typeof createContextFn === "function"
    ? createContextFn<MobileWidgetVisibility | null>(null)
    : ({} as React.Context<MobileWidgetVisibility | null>);

export interface WidgetWebViewSlotRegistration {
  readonly visible: boolean;
  readonly streaming: boolean;
  readonly sizeVisible?: number | undefined;
}

interface SlotEntry {
  readonly id: string;
  visible: boolean;
  streaming: boolean;
  sizeVisible: number;
  touchSeq: number;
}

export class WidgetWebViewLruPool {
  private readonly entries = new Map<string, SlotEntry>();
  private readonly hydrateTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private activeIds = new Set<string>();
  private readonly listeners = new Set<() => void>();
  private readonly cachedHeights = new Map<string, number>();
  private touchCounter = 0;
  private memoryWarning = false;
  private backgrounded = false;
  /** Optional progressive cap while waking from background so WebViews re-create 1 slot per frame. */
  private resumeCapLimit: number | null = null;

  getCap(): number {
    if (this.backgrounded) return MAX_ACTIVE_MOBILE_WEBVIEWS_BACKGROUND;
    const baseCap = this.memoryWarning
      ? MAX_ACTIVE_MOBILE_WEBVIEWS_MEMORY_WARNING
      : MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL;
    return this.resumeCapLimit === null ? baseCap : Math.min(baseCap, this.resumeCapLimit);
  }

  isMemoryWarningActive(): boolean {
    return this.memoryWarning;
  }

  isBackgrounded(): boolean {
    return this.backgrounded;
  }

  isActive(id: string): boolean {
    return this.activeIds.has(id);
  }

  getActiveCount(): number {
    return this.activeIds.size;
  }

  getActiveIds(): ReadonlyArray<string> {
    return Array.from(this.activeIds);
  }

  private clearHydrateTimer(id: string): void {
    const timer = this.hydrateTimers.get(id);
    if (timer !== undefined) {
      clearTimeout(timer);
      this.hydrateTimers.delete(id);
    }
  }

  updateSlot(
    id: string,
    input: WidgetWebViewSlotRegistration,
    options?: { readonly debounceHydrationMs?: number | undefined },
  ): boolean {
    const normalizedSizeVisible =
      typeof input.sizeVisible === "number" && Number.isFinite(input.sizeVisible)
        ? Math.max(0, input.sizeVisible)
        : input.visible
          ? 1
          : 0;
    const existing = this.entries.get(id);
    const debounceMs = options?.debounceHydrationMs ?? 0;
    if (existing) {
      const enteredFromOffscreen = !existing.visible && input.visible;
      const gainedVisibility =
        enteredFromOffscreen ||
        (!existing.streaming && input.streaming) ||
        normalizedSizeVisible > existing.sizeVisible;
      if (!input.visible && !input.streaming) {
        this.clearHydrateTimer(id);
      }
      if (
        debounceMs > 0 &&
        enteredFromOffscreen &&
        !input.streaming &&
        !this.activeIds.has(id)
      ) {
        existing.streaming = input.streaming;
        existing.sizeVisible = normalizedSizeVisible;
        if (!this.hydrateTimers.has(id)) {
          const timer = setTimeout(() => {
            this.hydrateTimers.delete(id);
            const current = this.entries.get(id);
            if (!current) return;
            current.visible = true;
            current.touchSeq = ++this.touchCounter;
            this.reconcile();
          }, debounceMs);
          this.hydrateTimers.set(id, timer);
        }
        return this.activeIds.has(id);
      }
      this.clearHydrateTimer(id);
      existing.visible = input.visible;
      existing.streaming = input.streaming;
      existing.sizeVisible = normalizedSizeVisible;
      if (gainedVisibility) {
        existing.touchSeq = ++this.touchCounter;
      }
    } else {
      this.clearHydrateTimer(id);
      this.entries.set(id, {
        id,
        visible: input.visible,
        streaming: input.streaming,
        sizeVisible: normalizedSizeVisible,
        touchSeq: ++this.touchCounter,
      });
    }
    this.reconcile();
    return this.activeIds.has(id);
  }

  touchSlot(id: string): boolean {
    const existing = this.entries.get(id);
    if (!existing) return false;
    this.clearHydrateTimer(id);
    existing.visible = true;
    existing.touchSeq = ++this.touchCounter;
    this.reconcile();
    return this.activeIds.has(id);
  }

  unregisterSlot(id: string): void {
    this.clearHydrateTimer(id);
    if (!this.entries.delete(id)) return;
    this.reconcile();
  }

  setMemoryWarning(active: boolean): number {
    this.memoryWarning = active;
    return this.reconcile();
  }

  setAppState(state: ReactNative.AppStateStatus | string): number {
    const nextBackgrounded = state === "background";
    if (nextBackgrounded === this.backgrounded && this.resumeCapLimit === null) {
      return 0;
    }
    this.backgrounded = nextBackgrounded;
    this.resumeCapLimit = null;
    return this.reconcile();
  }

  /**
   * Steps the foreground WebView cap up incrementally (1 slot per frame/step) after a warm resume
   * so multiple heavy WKWebView/WebView instances never initialize on the same tick.
   */
  stepForegroundRestore(slotBudget: number | null): number {
    if (this.backgrounded && slotBudget !== null) {
      this.backgrounded = false;
    }
    this.resumeCapLimit = slotBudget;
    return this.reconcile();
  }

  getCachedHeight(id: string): number | undefined {
    return this.cachedHeights.get(id);
  }

  setCachedHeight(id: string, height: number): void {
    if (!Number.isFinite(height) || height <= 0) return;
    const rounded = Math.ceil(height);
    if (this.cachedHeights.has(id)) {
      this.cachedHeights.delete(id);
    } else if (this.cachedHeights.size >= MAX_CACHED_WIDGET_HEIGHTS) {
      const oldestKey = this.cachedHeights.keys().next().value;
      if (oldestKey !== undefined) {
        this.cachedHeights.delete(oldestKey);
      }
    }
    this.cachedHeights.set(id, rounded);
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  reset(): void {
    for (const timer of this.hydrateTimers.values()) {
      clearTimeout(timer);
    }
    this.hydrateTimers.clear();
    this.entries.clear();
    this.activeIds = new Set();
    this.cachedHeights.clear();
    this.touchCounter = 0;
    this.memoryWarning = false;
    this.backgrounded = false;
    this.resumeCapLimit = null;
    this.notify();
  }

  private reconcile(): number {
    const cap = this.getCap();
    const nextActive = new Set<string>();
    if (cap > 0) {
      const candidates = Array.from(this.entries.values()).filter(
        (entry) => entry.visible || entry.streaming,
      );
      candidates.sort((left, right) => {
        if (left.streaming !== right.streaming) {
          return right.streaming ? 1 : -1;
        }
        if (left.visible !== right.visible) {
          return right.visible ? 1 : -1;
        }
        if (left.sizeVisible !== right.sizeVisible) {
          return right.sizeVisible - left.sizeVisible;
        }
        return right.touchSeq - left.touchSeq;
      });
      for (let index = 0; index < candidates.length && index < cap; index += 1) {
        nextActive.add(candidates[index]!.id);
      }
    }

    let evicted = 0;
    let changed = nextActive.size !== this.activeIds.size;
    for (const activeId of this.activeIds) {
      if (!nextActive.has(activeId)) {
        evicted += 1;
        changed = true;
      }
    }
    if (!changed) {
      for (const nextId of nextActive) {
        if (!this.activeIds.has(nextId)) {
          changed = true;
          break;
        }
      }
    }

    if (changed) {
      this.activeIds = nextActive;
      this.notify();
    }
    return evicted;
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export function createWidgetWebViewLruPool(): WidgetWebViewLruPool {
  return new WidgetWebViewLruPool();
}

export const mobileWidgetWebViewLru = createWidgetWebViewLruPool();

let attachedCoordinatorEpoch = -1;
let cancelStaggeredRestore: (() => void) | null = null;

function cancelWidgetWebViewRestore(): void {
  if (cancelStaggeredRestore === null) return;
  const cancel = cancelStaggeredRestore;
  cancelStaggeredRestore = null;
  cancel();
}

function scheduleNextRestoreStep(step: () => void): () => void {
  if (typeof globalThis.requestAnimationFrame === "function") {
    const frameId = globalThis.requestAnimationFrame(step);
    return () => globalThis.cancelAnimationFrame(frameId);
  }
  const timerId = setTimeout(step, 16);
  return () => clearTimeout(timerId);
}

function startStaggeredForegroundRestore(): void {
  cancelWidgetWebViewRestore();
  let slotBudget = 1;
  mobileWidgetWebViewLru.stepForegroundRestore(slotBudget);
  const advance = () => {
    cancelStaggeredRestore = null;
    if (mobileWidgetWebViewLru.isBackgrounded()) return;
    slotBudget += 1;
    if (slotBudget >= MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL) {
      mobileWidgetWebViewLru.stepForegroundRestore(null);
      return;
    }
    mobileWidgetWebViewLru.stepForegroundRestore(slotBudget);
    cancelStaggeredRestore = scheduleNextRestoreStep(advance);
  };
  if (MAX_ACTIVE_MOBILE_WEBVIEWS_NORMAL > 1) {
    cancelStaggeredRestore = scheduleNextRestoreStep(advance);
  } else {
    mobileWidgetWebViewLru.stepForegroundRestore(null);
  }
}

function ensureAppStateSubscription(): void {
  const currentEpoch = foregroundResumeCoordinator.lifecycleEpoch();
  if (attachedCoordinatorEpoch === currentEpoch) return;
  const appState = readOptionalExport(ReactNative, "AppState") as CoordinatorAppStateLike | undefined;
  if (typeof appState?.addEventListener !== "function") return;
  attachedCoordinatorEpoch = currentEpoch;
  if (typeof appState.currentState === "string") {
    mobileWidgetWebViewLru.setAppState(appState.currentState);
  }
  attachForegroundResumeAppState(appState, readOptionalExport(ReactNative, "Platform")?.OS);
  foregroundResumeCoordinator.subscribeBackground(() => {
    cancelWidgetWebViewRestore();
    mobileWidgetWebViewLru.setAppState("background");
  });
  foregroundResumeCoordinator.subscribeResume("afterPaint", () => {
    startStaggeredForegroundRestore();
  });
}

export function evictWidgetWebViewsOnMemoryWarning(): number {
  return mobileWidgetWebViewLru.setMemoryWarning(true);
}

export function clearWidgetWebViewMemoryWarning(): number {
  return mobileWidgetWebViewLru.setMemoryWarning(false);
}

export function getCachedWidgetHeight(id: string): number | undefined {
  return mobileWidgetWebViewLru.getCachedHeight(id);
}

export function setCachedWidgetHeight(id: string, height: number): void {
  mobileWidgetWebViewLru.setCachedHeight(id, height);
}

export function useWidgetWebViewSlot(
  id: string,
  options: {
    readonly enabled?: boolean | undefined;
    readonly visible: boolean;
    readonly streaming: boolean;
    readonly sizeVisible?: number | undefined;
    readonly pool?: WidgetWebViewLruPool | undefined;
  },
): boolean {
  const enabled = options.enabled ?? true;
  const pool = options.pool ?? mobileWidgetWebViewLru;
  const subscribe = React.useCallback(
    (listener: () => void) => (enabled ? pool.subscribe(listener) : () => undefined),
    [pool, enabled],
  );
  const getSnapshot = React.useCallback(
    () => (enabled ? pool.isActive(id) : false),
    [pool, id, enabled],
  );
  const active = React.useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  React.useEffect(() => {
    if (!enabled) return;
    if (pool === mobileWidgetWebViewLru) {
      ensureAppStateSubscription();
    }
    pool.updateSlot(
      id,
      {
        visible: options.visible,
        streaming: options.streaming,
        sizeVisible: options.sizeVisible,
      },
      { debounceHydrationMs: MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS },
    );
  }, [pool, id, enabled, options.visible, options.streaming, options.sizeVisible]);

  React.useEffect(() => {
    if (!enabled) return;
    return () => {
      pool.unregisterSlot(id);
    };
  }, [pool, id, enabled]);

  return active;
}
