import { useSyncExternalStore } from "react";
import * as ReactNative from "react-native";

type Listener = () => void;

function readOptionalExport<T, K extends keyof T>(mod: T, key: K): T[K] | undefined {
  try {
    return mod[key];
  } catch {
    return undefined;
  }
}

function subscribeAppState(onChange: Listener): () => void {
  const appState = readOptionalExport(ReactNative, "AppState");
  if (typeof appState?.addEventListener !== "function") {
    return () => undefined;
  }
  const subscription = appState.addEventListener("change", () => onChange());
  return () => subscription?.remove();
}

function isAppActive(): boolean {
  const current = readOptionalExport(ReactNative, "AppState")?.currentState;
  return current === undefined || current === "active";
}

export function useAppActive(): boolean {
  return useSyncExternalStore(subscribeAppState, isAppActive, isAppActive);
}

function isAppForeground(): boolean {
  const current = readOptionalExport(ReactNative, "AppState")?.currentState;
  return current === undefined || current !== "background";
}

/**
 * True unless the app is backgrounded. Unlike useAppActive, the transient
 * "inactive" state (Control Center, the app switcher, a system prompt) still
 * counts as foreground, so live streams do not reconnect around it.
 */
export function useAppForeground(): boolean {
  return useSyncExternalStore(subscribeAppState, isAppForeground, isAppForeground);
}

// Null until the native seed resolves; read as reduced so animated consumers
// never start motion a reduce-motion user has turned off.
let reduceMotionEnabled: boolean | null = null;
const reduceMotionListeners = new Set<Listener>();
let reduceMotionSubscription: { remove: () => void } | null = null;

function setReduceMotionEnabled(next: boolean) {
  if (next === reduceMotionEnabled) return;
  reduceMotionEnabled = next;
  for (const listener of reduceMotionListeners) listener();
}

export function subscribeReduceMotion(onChange: Listener): () => void {
  reduceMotionListeners.add(onChange);
  if (reduceMotionSubscription === null) {
    const accessibilityInfo = readOptionalExport(ReactNative, "AccessibilityInfo");
    if (
      typeof accessibilityInfo?.addEventListener === "function" &&
      typeof accessibilityInfo?.isReduceMotionEnabled === "function"
    ) {
      const subscription = accessibilityInfo.addEventListener(
        "reduceMotionChanged",
        setReduceMotionEnabled,
      );
      reduceMotionSubscription = subscription;
      // The native event only reports changes; seed the current value once per
      // observation, and drop a seed that resolves after observation stopped.
      void accessibilityInfo.isReduceMotionEnabled().then(
        (enabled) => {
          if (reduceMotionSubscription === subscription) setReduceMotionEnabled(enabled);
        },
        () => undefined,
      );
    }
  }
  return () => {
    reduceMotionListeners.delete(onChange);
    if (reduceMotionListeners.size === 0) {
      reduceMotionSubscription?.remove();
      reduceMotionSubscription = null;
      // Changes made while nobody observed were never reported, so the cached
      // value can be stale; the next subscriber reseeds from native.
      reduceMotionEnabled = null;
    }
  };
}

export function readReduceMotionEnabled(): boolean {
  return reduceMotionEnabled ?? true;
}

export function useReduceMotionEnabled(): boolean {
  return useSyncExternalStore(subscribeReduceMotion, readReduceMotionEnabled);
}
