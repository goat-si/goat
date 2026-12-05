// Shared Viewport LRU pool for Web / Desktop Visualize iframes (Part 12 Visualize).
// Enforces MAX_ACTIVE_WEB_WIDGETS = 4 concurrent live iframes across a thread timeline using one
// shared IntersectionObserver, dehydrating offscreen widgets to exact-height placeholders (0px scroll jump).

export const MAX_ACTIVE_WEB_WIDGETS = 4;

const MAX_HEIGHT_CACHE_ENTRIES = 512;
const VIEWPORT_ROOT_MARGIN = "400px 0px";

export interface WidgetViewportRegistration {
  readonly id: string;
  readonly element: Element | null;
  readonly pinned: boolean;
  readonly onActiveChange: (active: boolean) => void;
}

interface WidgetSlot {
  readonly id: string;
  element: Element | null;
  pinned: boolean;
  visible: boolean;
  active: boolean;
  lastTouchedAt: number;
  onActiveChange: (active: boolean) => void;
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
  let observer: IntersectionObserver | null = null;
  let touchClock = 0;

  const ensureObserver = (): IntersectionObserver | null => {
    if (observer !== null) return observer;
    if (typeof IntersectionObserver === "undefined") return null;
    observer = new IntersectionObserver(
      (entries) => {
        let changed = false;
        for (const entry of entries) {
          const id = elementToId.get(entry.target);
          if (!id) continue;
          const slot = slots.get(id);
          if (!slot) continue;
          const nextVisible = entry.isIntersecting;
          if (slot.visible !== nextVisible) {
            slot.visible = nextVisible;
            if (nextVisible) slot.lastTouchedAt = ++touchClock;
            changed = true;
          }
        }
        if (changed) rebalance();
      },
      { rootMargin: VIEWPORT_ROOT_MARGIN },
    );
    return observer;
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
    if (existing?.element && observer) {
      observer.unobserve(existing.element);
    }

    const io = input.element ? ensureObserver() : null;
    const initialVisible = input.pinned || io === null;
    const slot: WidgetSlot = {
      id: input.id,
      element: input.element,
      pinned: input.pinned,
      visible: initialVisible,
      active: false,
      lastTouchedAt: ++touchClock,
      onActiveChange: input.onActiveChange,
    };
    slots.set(input.id, slot);
    if (input.element) {
      elementToId.set(input.element, input.id);
      io?.observe(input.element);
    }
    rebalance();

    return () => {
      const current = slots.get(input.id);
      if (current !== slot) return;
      if (slot.element) {
        observer?.unobserve(slot.element);
        elementToId.delete(slot.element);
      }
      slots.delete(input.id);
      if (slots.size === 0 && observer) {
        observer.disconnect();
        observer = null;
      } else {
        rebalance();
      }
    };
  };

  const setPinned = (id: string, pinned: boolean): void => {
    const slot = slots.get(id);
    if (!slot || slot.pinned === pinned) return;
    slot.pinned = pinned;
    if (pinned) slot.lastTouchedAt = ++touchClock;
    rebalance();
  };

  const setVisible = (id: string, visible: boolean): void => {
    const slot = slots.get(id);
    if (!slot || slot.visible === visible) return;
    slot.visible = visible;
    if (visible) slot.lastTouchedAt = ++touchClock;
    rebalance();
  };

  const touch = (id: string): void => {
    const slot = slots.get(id);
    if (!slot) return;
    slot.visible = true;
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

  const getActiveCount = (): number => {
    let count = 0;
    for (const slot of slots.values()) {
      if (slot.active) count++;
    }
    return count;
  };

  const dispose = (): void => {
    observer?.disconnect();
    observer = null;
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
