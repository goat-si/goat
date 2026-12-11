import {
  LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
  LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
} from "../features/agent-awareness/penLiveActivityBridge";
import {
  WATCH_SYNC_LOW_POWER_INTERVAL_MS,
  WATCH_SYNC_MIN_INTERVAL_MS,
} from "../features/watch/watchCompanionBridge";
import { DIRECT_SOCKET_BACKGROUND_CLOSE_MS } from "./mobile-socket-governor";
import { MOBILE_BACKGROUND_PEER_RELEASE_MS } from "./one-hop-demand-loop";

/** 10s peer socket release mark shared with Android BackgroundQuiesce and iOS GoatBackgroundQuiesceModule. */
export const BACKGROUND_QUIESCE_PEER_RELEASE_MS = MOBILE_BACKGROUND_PEER_RELEASE_MS;
/** 30s direct socket close mark shared with Android BackgroundQuiesce and iOS GoatBackgroundQuiesceModule. */
export const BACKGROUND_QUIESCE_DIRECT_CLOSE_MS = DIRECT_SOCKET_BACKGROUND_CLOSE_MS;

export const DEFAULT_WIDGET_PRESENCE_CACHE_TTL_MS = 30_000;

export interface BackgroundQuiesceEvent {
  readonly markMs: number;
  readonly lowPowerMode: boolean;
}

export interface LowPowerModeEvent {
  readonly lowPowerMode: boolean;
}

export interface BatteryErgonomicsPolicy {
  readonly liveActivityCoalesceMs: number;
  readonly widgetRefreshMinIntervalMs: number;
  readonly watchSyncMinIntervalMs: number;
  readonly allowSpeculativePrefetch: boolean;
}

interface GoatBackgroundQuiesceNativeModule {
  isLowPowerModeEnabled?(): boolean;
  getQuiesceMarksMs?(): ReadonlyArray<number>;
  addListener?(
    eventName: "onBackgroundQuiesce" | "onLowPowerModeChanged",
    listener: (event: unknown) => void,
  ): { remove(): void };
}

interface GoatWidgetPresenceIosNativeModule {
  hasInstalledWidget?(kind: string): Promise<boolean>;
}

interface GoatWidgetExpiryAndroidNativeModule {
  hasInstalledWidgets?(name: string): Promise<boolean>;
}

interface ExpoModulesHost {
  readonly expo?: {
    readonly modules?: {
      readonly GoatBackgroundQuiesce?: GoatBackgroundQuiesceNativeModule;
      readonly GoatWidgetPresence?: GoatWidgetPresenceIosNativeModule;
      readonly GoatWidgetExpiry?: GoatWidgetExpiryAndroidNativeModule;
    };
  };
}

export interface NativeQuiesceEventSource {
  readonly addListener: (
    eventName: "onBackgroundQuiesce",
    listener: (event: BackgroundQuiesceEvent) => void,
  ) => { remove(): void };
}

function getExpoModules() {
  return (globalThis as unknown as ExpoModulesHost).expo?.modules;
}

function getBackgroundQuiesceModule(): GoatBackgroundQuiesceNativeModule | null {
  return getExpoModules()?.GoatBackgroundQuiesce ?? null;
}

export function isLowPowerModeEnabled(): boolean {
  try {
    return getBackgroundQuiesceModule()?.isLowPowerModeEnabled?.() === true;
  } catch {
    return false;
  }
}

export function subscribeNativeBackgroundQuiesce(
  listener: (event: BackgroundQuiesceEvent) => void,
  source?: NativeQuiesceEventSource | null,
): () => void {
  if (source !== undefined) {
    if (source === null) return () => {};
    const sub = source.addListener("onBackgroundQuiesce", listener);
    return () => sub.remove();
  }
  const mod = getBackgroundQuiesceModule();
  if (!mod || typeof mod.addListener !== "function") return () => {};
  const sub = mod.addListener("onBackgroundQuiesce", (raw) => {
    if (typeof raw !== "object" || raw === null) return;
    const record = raw as Record<string, unknown>;
    const markMs =
      typeof record.markMs === "number" ? record.markMs : BACKGROUND_QUIESCE_PEER_RELEASE_MS;
    const lowPowerMode = record.lowPowerMode === true;
    listener({ markMs, lowPowerMode });
  });
  return () => sub.remove();
}

export function subscribeLowPowerMode(listener: (event: LowPowerModeEvent) => void): () => void {
  const mod = getBackgroundQuiesceModule();
  if (!mod || typeof mod.addListener !== "function") return () => {};
  const sub = mod.addListener("onLowPowerModeChanged", (raw) => {
    if (typeof raw !== "object" || raw === null) return;
    const record = raw as Record<string, unknown>;
    listener({ lowPowerMode: record.lowPowerMode === true });
  });
  return () => sub.remove();
}

export function resolveBatteryErgonomicsPolicy(input: {
  readonly lowPowerMode: boolean;
  readonly appState: "active" | "inactive" | "background" | "unknown";
}): BatteryErgonomicsPolicy {
  if (input.appState === "background") {
    return {
      liveActivityCoalesceMs: LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
      widgetRefreshMinIntervalMs: 300_000,
      watchSyncMinIntervalMs: 30_000,
      allowSpeculativePrefetch: false,
    };
  }
  if (input.lowPowerMode) {
    return {
      liveActivityCoalesceMs: LIVE_ACTIVITY_LOW_POWER_COALESCE_MS,
      widgetRefreshMinIntervalMs: 120_000,
      watchSyncMinIntervalMs: WATCH_SYNC_LOW_POWER_INTERVAL_MS,
      allowSpeculativePrefetch: false,
    };
  }
  return {
    liveActivityCoalesceMs: LIVE_ACTIVITY_PROGRESS_COALESCE_MS,
    widgetRefreshMinIntervalMs: 30_000,
    watchSyncMinIntervalMs: WATCH_SYNC_MIN_INTERVAL_MS,
    allowSpeculativePrefetch: true,
  };
}

export interface WidgetPresenceGateDeps {
  readonly now?: () => number;
  readonly cacheTtlMs?: number;
  readonly queryInstalled?: (widgetName: string) => Promise<boolean>;
}

export interface WidgetPresenceGateController {
  readonly shouldPublish: (widgetName: string) => Promise<boolean>;
  readonly invalidate: (widgetName?: string) => void;
  /** Called after each invalidation (with its widget name, or undefined for all); returns the unsubscribe. */
  readonly onInvalidate: (listener: (widgetName: string | undefined) => void) => () => void;
}

async function queryNativeWidgetInstalled(widgetName: string): Promise<boolean> {
  const modules = getExpoModules();
  if (typeof modules?.GoatWidgetPresence?.hasInstalledWidget === "function") {
    return modules.GoatWidgetPresence.hasInstalledWidget(widgetName);
  }
  if (typeof modules?.GoatWidgetExpiry?.hasInstalledWidgets === "function") {
    return modules.GoatWidgetExpiry.hasInstalledWidgets(widgetName);
  }
  return true;
}

/**
 * Cross-platform widget presence gate that skips redundant widget timeline/snapshot pushes
 * when no widget instance is installed, while failing open on transient OS query errors.
 */
export function createWidgetPresenceGate(
  deps: WidgetPresenceGateDeps = {},
): WidgetPresenceGateController {
  const now = deps.now ?? Date.now;
  const cacheTtlMs = Math.max(1_000, deps.cacheTtlMs ?? DEFAULT_WIDGET_PRESENCE_CACHE_TTL_MS);
  const queryInstalled = deps.queryInstalled ?? queryNativeWidgetInstalled;
  const cache = new Map<string, { readonly installed: boolean; readonly observedAtMs: number }>();
  const invalidationListeners = new Set<(widgetName: string | undefined) => void>();

  const shouldPublish = async (widgetName: string): Promise<boolean> => {
    const currentMs = now();
    const cached = cache.get(widgetName);
    if (
      cached !== undefined &&
      currentMs >= cached.observedAtMs &&
      currentMs - cached.observedAtMs < cacheTtlMs
    ) {
      return cached.installed;
    }
    try {
      const installed = await queryInstalled(widgetName);
      cache.set(widgetName, { installed, observedAtMs: currentMs });
      return installed;
    } catch {
      return true;
    }
  };

  const invalidate = (widgetName?: string): void => {
    if (widgetName === undefined) {
      cache.clear();
    } else {
      cache.delete(widgetName);
    }
    for (const listener of [...invalidationListeners]) {
      try {
        listener(widgetName);
      } catch {
        // one publisher's failure never stops the others
      }
    }
  };

  const onInvalidate = (listener: (widgetName: string | undefined) => void): (() => void) => {
    invalidationListeners.add(listener);
    return () => {
      invalidationListeners.delete(listener);
    };
  };

  return { shouldPublish, invalidate, onInvalidate };
}

export const sharedWidgetPresenceGate: WidgetPresenceGateController = createWidgetPresenceGate();
