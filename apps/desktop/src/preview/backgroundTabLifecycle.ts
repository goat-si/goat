export type BackgroundTabTier = "active" | "frozen" | "unloaded" | "closed";

export const DEFAULT_FREEZE_DELAY_MS = 15_000;
export const DEFAULT_UNLOAD_DELAY_MS = 5 * 60_000;
export const DEFAULT_IDLE_CLOSE_DELAY_MS = 15 * 60_000;
export const DEFAULT_MAX_WARM_TABS = 4;

export interface BackgroundTabMeta {
  readonly tabId: string;
  readonly tier: BackgroundTabTier;
  readonly lastActiveAt: number;
  readonly audioMuted: boolean;
  readonly isBackgroundOrAgent: boolean;
}

export interface BackgroundTabEligibility {
  readonly audible?: boolean;
  readonly capturing?: boolean;
  readonly downloading?: boolean;
  readonly pictureInPicture?: boolean;
  readonly loading?: boolean;
  readonly controllerActive?: boolean;
  readonly stayAwake?: boolean;
  readonly pinned?: boolean;
}

export interface StrictCloseTabResult {
  readonly closed: boolean;
  readonly reason: "closed" | "not_found" | "already_closing";
}

export interface BackgroundTabLifecycleDeps {
  readonly now?: () => number;
  readonly freezeDelayMs?: number;
  readonly unloadDelayMs?: number;
  readonly idleCloseDelayMs?: number;
  readonly maxWarmTabs?: number;
  readonly defaultMuteBackgroundTabs?: boolean;
  readonly isEligibleToSleep?: (tabId: string) => BackgroundTabEligibility;
  readonly onFreeze: (tabId: string) => Promise<void> | void;
  readonly onResume: (tabId: string) => Promise<void> | void;
  readonly onUnload: (tabId: string) => Promise<void> | void;
  readonly onIdleClose: (tabId: string) => Promise<void> | void;
  readonly onApplyAudioMuted?: (tabId: string, muted: boolean) => void;
  readonly onStrictClose: (tabId: string) => Promise<void>;
}

function canSuspend(eligibility: BackgroundTabEligibility): boolean {
  return !(
    eligibility.audible ||
    eligibility.capturing ||
    eligibility.downloading ||
    eligibility.pictureInPicture ||
    eligibility.loading ||
    eligibility.controllerActive ||
    eligibility.stayAwake ||
    eligibility.pinned
  );
}

/**
 * Tiered background tab lifecycle controller:
 * - Tiers: active -> frozen -> unloaded -> idle-closed
 * - Bounded LRU warm-set eviction
 * - Default mute for background/agent tabs
 * - Strict `closeTabStrict(tabId)` that refuses missing tabs and awaits in-flight close cleanly
 */
export function createBackgroundTabLifecycle(deps: BackgroundTabLifecycleDeps) {
  const now = deps.now ?? Date.now;
  const freezeDelayMs = deps.freezeDelayMs ?? DEFAULT_FREEZE_DELAY_MS;
  const unloadDelayMs = deps.unloadDelayMs ?? DEFAULT_UNLOAD_DELAY_MS;
  const idleCloseDelayMs = deps.idleCloseDelayMs ?? DEFAULT_IDLE_CLOSE_DELAY_MS;
  const maxWarmTabs = Math.max(1, deps.maxWarmTabs ?? DEFAULT_MAX_WARM_TABS);
  const defaultMuteBackgroundTabs = deps.defaultMuteBackgroundTabs ?? true;

  const tabs = new Map<string, BackgroundTabMeta>();
  const closing = new Map<string, Promise<void>>();
  let activeTabId: string | null = null;

  const registerTab = (tabId: string, options?: { readonly isBackgroundOrAgent?: boolean; readonly audioMuted?: boolean }): BackgroundTabMeta => {
    const isBackgroundOrAgent = options?.isBackgroundOrAgent ?? false;
    const audioMuted =
      options?.audioMuted !== undefined
        ? options.audioMuted
        : isBackgroundOrAgent && defaultMuteBackgroundTabs;
    const meta: BackgroundTabMeta = {
      tabId,
      tier: "active",
      lastActiveAt: now(),
      audioMuted,
      isBackgroundOrAgent,
    };
    tabs.set(tabId, meta);
    if (audioMuted) deps.onApplyAudioMuted?.(tabId, true);
    return meta;
  };

  const activateTab = async (tabId: string): Promise<void> => {
    activeTabId = tabId;
    const existing = tabs.get(tabId);
    if (!existing) {
      registerTab(tabId, { isBackgroundOrAgent: false });
      return;
    }
    const prevTier = existing.tier;
    tabs.set(tabId, { ...existing, tier: "active", lastActiveAt: now() });
    if (prevTier === "frozen" || prevTier === "unloaded") {
      await deps.onResume(tabId);
    }
  };

  const setAudioMuted = (tabId: string, muted: boolean): boolean => {
    const existing = tabs.get(tabId);
    if (!existing) return false;
    tabs.set(tabId, { ...existing, audioMuted: muted });
    deps.onApplyAudioMuted?.(tabId, muted);
    return true;
  };

  const closeTabStrict = async (tabId: string): Promise<StrictCloseTabResult> => {
    const inFlight = closing.get(tabId);
    if (inFlight !== undefined) {
      await inFlight;
      return { closed: true, reason: "already_closing" };
    }
    if (!tabs.has(tabId)) {
      return { closed: false, reason: "not_found" };
    }
    const work = (async () => {
      try {
        await deps.onStrictClose(tabId);
      } finally {
        tabs.delete(tabId);
        if (activeTabId === tabId) activeTabId = null;
        closing.delete(tabId);
      }
    })();
    closing.set(tabId, work);
    await work;
    return { closed: true, reason: "closed" };
  };

  /**
   * Advances tiered lifecycle transitions (freeze -> unload -> idle close) and enforces LRU warm cap.
   */
  const sweep = async (): Promise<{
    readonly frozen: ReadonlyArray<string>;
    readonly unloaded: ReadonlyArray<string>;
    readonly closed: ReadonlyArray<string>;
  }> => {
    const currentNow = now();
    const frozen: string[] = [];
    const unloaded: string[] = [];
    const closed: string[] = [];

    const background = [...tabs.values()]
      .filter((t) => t.tabId !== activeTabId && !closing.has(t.tabId))
      .sort((a, b) => a.lastActiveAt - b.lastActiveAt);

    for (const tab of background) {
      const eligibility = deps.isEligibleToSleep?.(tab.tabId) ?? {};
      if (!canSuspend(eligibility)) continue;
      const idleMs = currentNow - tab.lastActiveAt;
      if (idleMs >= idleCloseDelayMs && tab.tier !== "closed") {
        tabs.set(tab.tabId, { ...tab, tier: "closed" });
        await deps.onIdleClose(tab.tabId);
        tabs.delete(tab.tabId);
        closed.push(tab.tabId);
      } else if (idleMs >= unloadDelayMs && (tab.tier === "active" || tab.tier === "frozen")) {
        tabs.set(tab.tabId, { ...tab, tier: "unloaded" });
        await deps.onUnload(tab.tabId);
        unloaded.push(tab.tabId);
      } else if (idleMs >= freezeDelayMs && tab.tier === "active") {
        tabs.set(tab.tabId, { ...tab, tier: "frozen" });
        await deps.onFreeze(tab.tabId);
        frozen.push(tab.tabId);
      }
    }

    // Enforce LRU warm cap across remaining non-unloaded tabs (active + frozen)
    const warmTabs = [...tabs.values()]
      .filter((t) => t.tier === "active" || t.tier === "frozen")
      .sort((a, b) => a.lastActiveAt - b.lastActiveAt);
    let excess = warmTabs.length - maxWarmTabs;
    for (const tab of warmTabs) {
      if (excess <= 0) break;
      if (tab.tabId === activeTabId || closing.has(tab.tabId)) continue;
      const eligibility = deps.isEligibleToSleep?.(tab.tabId) ?? {};
      if (!canSuspend(eligibility)) continue;
      tabs.set(tab.tabId, { ...tab, tier: "unloaded" });
      await deps.onUnload(tab.tabId);
      unloaded.push(tab.tabId);
      excess -= 1;
    }

    return { frozen, unloaded, closed };
  };

  return {
    registerTab,
    activateTab,
    setAudioMuted,
    closeTabStrict,
    sweep,
    getTab: (tabId: string): BackgroundTabMeta | undefined => tabs.get(tabId),
    listTabs: (): ReadonlyArray<BackgroundTabMeta> => [...tabs.values()],
  };
}
