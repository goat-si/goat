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

type AppStateEvents = {
  addEventListener(event: "blur" | "focus", listener: () => void): { remove(): void } | undefined;
};

/**
 * Android never reports "inactive": Recents, the notification shade, split screen and system dialogs take window
 * focus and send "blur" (then "focus" on return) while AppState stays "active". Calls the listener on each blur on
 * Android; does nothing on iOS, where "inactive" already covers these.
 */
export function subscribeAndroidBlur(
  appState: AppStateEvents,
  platformOS: string | undefined,
  onBlur: Listener,
): () => void {
  if (platformOS !== "android") return () => undefined;
  const subscription = appState.addEventListener("blur", () => onBlur());
  return () => subscription?.remove();
}

// One set of native subscriptions shared by every hook. `blurred` is only known while subscribed: it is reset
// when the last observer leaves, so a focus sent while nobody listened cannot leave the app reading as inactive.
const appStateListeners = new Set<Listener>();
let appStateSubscriptions: Array<{ remove(): void } | undefined> = [];
let blurred = false;

function setBlurred(next: boolean) {
  if (next === blurred) return;
  blurred = next;
  for (const listener of appStateListeners) listener();
}

function subscribeAppState(onChange: Listener): () => void {
  const appState = readOptionalExport(ReactNative, "AppState");
  if (typeof appState?.addEventListener !== "function") {
    return () => undefined;
  }
  appStateListeners.add(onChange);
  if (appStateListeners.size === 1) {
    appStateSubscriptions = [
      appState.addEventListener("change", (state) => {
        // Leaving or returning to the foreground ends a blur; "focus" may follow, and is then a no-op.
        if (state === "active" || state === "background") blurred = false;
        for (const listener of appStateListeners) listener();
      }),
    ];
    if (readOptionalExport(ReactNative, "Platform")?.OS === "android") {
      appStateSubscriptions.push(
        appState.addEventListener("blur", () => setBlurred(true)),
        appState.addEventListener("focus", () => setBlurred(false)),
      );
    }
  }
  return () => {
    if (!appStateListeners.delete(onChange) || appStateListeners.size > 0) return;
    for (const subscription of appStateSubscriptions) subscription?.remove();
    appStateSubscriptions = [];
    blurred = false;
  };
}

function isAppActive(): boolean {
  const current = readOptionalExport(ReactNative, "AppState")?.currentState;
  return (current === undefined || current === "active") && !blurred;
}

/** False in the background and while the app is covered: iOS "inactive", Android blur. */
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
