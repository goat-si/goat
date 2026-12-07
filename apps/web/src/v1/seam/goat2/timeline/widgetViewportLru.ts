// Shared Viewport LRU pool for Web / Desktop Visualize iframes (Part 12 Visualize).
// Enforces MAX_ACTIVE_WEB_WIDGETS = 4 concurrent live iframes across a thread timeline using
// shared IntersectionObservers with asymmetric mount/evict hysteresis, 120ms scroll-fling
// hydration debounce, and strict in-viewport visibility tracking for rAF pause/resume.

export const MAX_ACTIVE_WEB_WIDGETS = 4;
export const WIDGET_HYDRATION_DEBOUNCE_MS = 120;
export const WIDGET_MOUNT_ROOT_MARGIN = "250px 0px";
export const WIDGET_EVICT_ROOT_MARGIN = "600px 0px";

const MAX_HEIGHT_CACHE_ENTRIES = 512;

export interface WidgetViewportRegistration {
  readonly id: string;
  readonly element: Element | null;
  readonly pinned: boolean;
  readonly onActiveChange: (active: boolean) => void;
  readonly onInViewportChange?: ((inViewport: boolean) => void) | undefined;
}

interface WidgetSlot {
  readonly id: string;
  element: Element | null;
  pinned: boolean;
  visible: boolean;
  inMountZone: boolean;
  inEvictZone: boolean;
  inViewport: boolean;
  active: boolean;
  lastTouchedAt: number;
  hydrateTimer: ReturnType<typeof setTimeout> | null;
  onActiveChange: (active: boolean) => void;
  onInViewportChange?: ((inViewport: boolean) => void) | undefined;
}

export interface WidgetViewportLru {
  readonly maxActive: number;
  register(input: WidgetViewportRegistration): () => void;
  setPinned(id: string, pinned: boolean): void;
  setVisible(id: string, visible: boolean): void;
  touch(id: string): void;
  setCachedHeight(id: string, height: number): void;
  getCachedHeight(id: string): number | undefined;
  isActive(id: string): boolean;
  isInViewport(id: string): boolean;
  getActiveCount(): number;
  dispose(): void;
}

export function createWidgetViewportLru(
  maxActive: number = MAX_ACTIVE_WEB_WIDGETS,
): WidgetViewportLru {
  const limit = Math.max(1, Math.floor(maxActive));
  const slots = new Map<string, WidgetSlot>();
  const elementToId = new WeakMap<Element, string>();
  const heightCache = new Map<string, number>();
  let mountObserver: IntersectionObserver | null = null;
  let evictObserver: IntersectionObserver | null = null;
  let viewportObserver: IntersectionObserver | null = null;
  let touchClock = 0;

  const clearHydrateTimer = (slot: WidgetSlot): void => {
    if (slot.hydrateTimer !== null) {
      clearTimeout(slot.hydrateTimer);
      slot.hydrateTimer = null;
    }
  };

  const ensureObservers = (): boolean => {
    if (mountObserver !== null) return true;
    if (typeof IntersectionObserver === "undefined") return false;
    mountObserver = new IntersectionObserver(
      (entries) => {
        let changed = false;
        for (const entry of entries) {
          const id = elementToId.get(entry.target);
          if (!id) continue;
          const slot = slots.get(id);
          if (!slot) continue;
          const entered = entry.isIntersecting;
          slot.inMountZone = entered;
          if (entered) {
            slot.inEvictZone = true;
            if (slot.visible || slot.pinned) {
              clearHydrateTimer(slot);
              if (!slot.visible) {
                slot.visible = true;
                slot.lastTouchedAt = ++touchClock;
                changed = true;
              }
            } else if (slot.hydrateTimer === null) {
              slot.hydrateTimer = setTimeout(() => {
                slot.hydrateTimer = null;
                if (slots.get(slot.id) !== slot || !slot.inMountZone) return;
                if (!slot.visible) {
                  slot.visible = true;
                  slot.lastTouchedAt = ++touchClock;
                  rebalance();
                }
              }, WIDGET_HYDRATION_DEBOUNCE_MS);
            }
          } else {
            // Left inner mount zone before debounce fired -> cancel scroll-fling hydration.
            clearHydrateTimer(slot);
          }
        }
        if (changed) rebalance();
      },
      { rootMargin: WIDGET_MOUNT_ROOT_MARGIN },
    );

    evictObserver = new IntersectionObserver(
      (entries) => {
        let changed = false;
        for (const entry of entries) {
          const id = elementToId.get(entry.target);
          if (!id) continue;
          const slot = slots.get(id);
          if (!slot) continue;
          const insideEvictZone = entry.isIntersecting;
          slot.inEvictZone = insideEvictZone;
          if (!insideEvictZone) {
            clearHydrateTimer(slot);
            if (slot.visible) {
              slot.visible = false;
              changed = true;
            }
          }
        }
        if (changed) rebalance();
      },
      { rootMargin: WIDGET_EVICT_ROOT_MARGIN },
    );

    viewportObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const id = elementToId.get(entry.target);
          if (!id) continue;
          const slot = slots.get(id);
          if (!slot) continue;
          const nextInViewport = entry.isIntersecting;
          if (slot.inViewport !== nextInViewport) {
            slot.inViewport = nextInViewport;
            slot.onInViewportChange?.(nextInViewport);
          }
        }
      },
      { rootMargin: "0px" },
    );
    return true;
  };

  const unobserveElement = (el: Element): void => {
    mountObserver?.unobserve(el);
    evictObserver?.unobserve(el);
    viewportObserver?.unobserve(el);
  };

  const disconnectObservers = (): void => {
    mountObserver?.disconnect();
    evictObserver?.disconnect();
    viewportObserver?.disconnect();
    mountObserver = null;
    evictObserver = null;
    viewportObserver = null;
  };

  const rebalance = (): void => {
    const eligible: WidgetSlot[] = [];
    for (const slot of slots.values()) {
      if (slot.pinned || slot.visible) {
        eligible.push(slot);
      }
    }
    eligible.sort((left, right) => {
      if (left.pinned !== right.pinned) return left.pinned ? -1 : 1;
      if (left.visible !== right.visible) return left.visible ? -1 : 1;
      return right.lastTouchedAt - left.lastTouchedAt;
    });

    const nextActiveIds = new Set<string>();
    for (let i = 0; i < eligible.length && nextActiveIds.size < limit; i++) {
      const candidate = eligible[i];
      if (candidate) nextActiveIds.add(candidate.id);
    }

    const notifications: Array<{ slot: WidgetSlot; active: boolean }> = [];
    for (const slot of slots.values()) {
      const nextActive = nextActiveIds.has(slot.id);
      if (slot.active !== nextActive) {
        slot.active = nextActive;
        notifications.push({ slot, active: nextActive });
      }
    }
    for (const { slot, active } of notifications) {
      slot.onActiveChange(active);
    }
  };

  const register = (input: WidgetViewportRegistration): (() => void) => {
    const existing = slots.get(input.id);
    if (existing) {
      clearHydrateTimer(existing);
      if (existing.element) unobserveElement(existing.element);
    }

    const hasObservers = input.element ? ensureObservers() : false;
    const isElementAlreadyInMountZone = (): boolean => {
      if (!input.element || !input.element.isConnected || typeof window === "undefined") {
        return false;
      }
      const rect = input.element.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return false;
      const vh = window.innerHeight || 0;
      const vw = window.innerWidth || 0;
      return rect.bottom >= -250 && rect.top <= vh + 250 && rect.right >= 0 && rect.left <= vw;
    };
    const initialVisible = input.pinned || !hasObservers || isElementAlreadyInMountZone();
    const slot: WidgetSlot = {
      id: input.id,
      element: input.element,
      pinned: input.pinned,
      visible: initialVisible,
      inMountZone: initialVisible,
      inEvictZone: initialVisible,
      inViewport: initialVisible,
      active: false,
      lastTouchedAt: ++touchClock,
      hydrateTimer: null,
      onActiveChange: input.onActiveChange,
      onInViewportChange: input.onInViewportChange,
    };
    slots.set(input.id, slot);
    if (input.element) {
      elementToId.set(input.element, input.id);
      if (hasObservers) {
        mountObserver?.observe(input.element);
        evictObserver?.observe(input.element);
        viewportObserver?.observe(input.element);
      }
    }
    rebalance();

    return () => {
      const current = slots.get(input.id);
      if (current !== slot) return;
      clearHydrateTimer(slot);
      if (slot.element) {
        unobserveElement(slot.element);
        elementToId.delete(slot.element);
      }
      slots.delete(input.id);
      if (slots.size === 0) {
        disconnectObservers();
      } else {
        rebalance();
      }
    };
  };

  const setPinned = (id: string, pinned: boolean): void => {
    const slot = slots.get(id);
    if (!slot || slot.pinned === pinned) return;
    slot.pinned = pinned;
    if (pinned) {
      clearHydrateTimer(slot);
      slot.lastTouchedAt = ++touchClock;
    }
    rebalance();
  };

  const setVisible = (id: string, visible: boolean): void => {
    const slot = slots.get(id);
    if (!slot || slot.visible === visible) return;
    clearHydrateTimer(slot);
    slot.visible = visible;
    slot.inMountZone = visible;
    slot.inEvictZone = visible;
    if (visible) slot.lastTouchedAt = ++touchClock;
    rebalance();
  };

  const touch = (id: string): void => {
    const slot = slots.get(id);
    if (!slot) return;
    clearHydrateTimer(slot);
    slot.visible = true;
    slot.inMountZone = true;
    slot.inEvictZone = true;
    slot.lastTouchedAt = ++touchClock;
    rebalance();
  };

  const setCachedHeight = (id: string, height: number): void => {
    if (!Number.isFinite(height) || height <= 0) return;
    const rounded = Math.ceil(height);
    heightCache.delete(id);
    heightCache.set(id, rounded);
    while (heightCache.size > MAX_HEIGHT_CACHE_ENTRIES) {
      const oldest = heightCache.keys().next().value;
      if (oldest === undefined) break;
      heightCache.delete(oldest);
    }
  };

  const getCachedHeight = (id: string): number | undefined => heightCache.get(id);

  const isActive = (id: string): boolean => slots.get(id)?.active === true;

  const isInViewport = (id: string): boolean => slots.get(id)?.inViewport === true;

  const getActiveCount = (): number => {
    let count = 0;
    for (const slot of slots.values()) {
      if (slot.active) count++;
    }
    return count;
  };

  const dispose = (): void => {
    for (const slot of slots.values()) {
      clearHydrateTimer(slot);
    }
    disconnectObservers();
    slots.clear();
    heightCache.clear();
  };

  return {
    maxActive: limit,
    register,
    setPinned,
    setVisible,
    touch,
    setCachedHeight,
    getCachedHeight,
    isActive,
    isInViewport,
    getActiveCount,
    dispose,
  };
}

let sharedPool: WidgetViewportLru | null = null;

export function getSharedWidgetViewportLru(): WidgetViewportLru {
  if (sharedPool === null) {
    sharedPool = createWidgetViewportLru(MAX_ACTIVE_WEB_WIDGETS);
  }
  return sharedPool;
}

export function __resetWidgetViewportLruForTests(): void {
  sharedPool?.dispose();
  sharedPool = null;
}
