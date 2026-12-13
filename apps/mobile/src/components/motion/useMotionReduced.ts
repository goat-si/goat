import { useEffect, useState } from "react";
import * as ReactNative from "react-native";
import { readReanimatedExport } from "./reanimatedSafe";

function readOptionalExport<T, K extends keyof T>(mod: T, key: K): T[K] | undefined {
  try {
    return mod[key];
  } catch {
    return undefined;
  }
}

function useFallbackReducedMotion(): boolean {
  return false;
}

const useSystemReducedMotion =
  readReanimatedExport("useReducedMotion") ?? useFallbackReducedMotion;

type AccessibilityInfoLike = {
  readonly isReduceMotionEnabled?: () => Promise<boolean>;
  readonly addEventListener?: (
    eventName: "reduceMotionChanged",
    handler: (enabled: boolean) => void,
  ) => { readonly remove?: () => void };
};

let latestReducedMotion: boolean | null = null;
const listeners = new Set<(enabled: boolean) => void>();
let nativeSubscription: { readonly remove?: () => void } | null = null;

function publishReducedMotion(enabled: boolean): void {
  latestReducedMotion = enabled;
  for (const listener of listeners) listener(enabled);
}

function subscribeReducedMotion(listener: (enabled: boolean) => void): () => void {
  const info = readOptionalExport(ReactNative, "AccessibilityInfo") as
    | AccessibilityInfoLike
    | undefined;
  if (typeof info?.addEventListener !== "function") {
    return () => undefined;
  }
  listeners.add(listener);
  if (latestReducedMotion !== null) {
    listener(latestReducedMotion);
  }
  if (listeners.size === 1) {
    const subscription = info.addEventListener("reduceMotionChanged", (enabled) => {
      publishReducedMotion(Boolean(enabled));
    });
    nativeSubscription = subscription;
    if (typeof info.isReduceMotionEnabled === "function") {
      void info.isReduceMotionEnabled().then(
        (enabled) => {
          if (nativeSubscription === subscription) {
            publishReducedMotion(Boolean(enabled));
          }
        },
        () => undefined,
      );
    }
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      nativeSubscription?.remove?.();
      nativeSubscription = null;
      latestReducedMotion = null;
    }
  };
}

/**
 * Synchronous frame-0 Reduce Motion state (via Reanimated's `useReducedMotion`) combined with a
 * shared live `AccessibilityInfo` subscription so late-mounting screens never see a stale startup
 * snapshot after Reduce Motion toggles mid-session.
 */
export function useMotionReduced(): boolean {
  const initialReduced = useSystemReducedMotion();
  const [liveReduced, setLiveReduced] = useState<boolean | null>(() => latestReducedMotion);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to shared OS reduce-motion updates for live motion compliance
  useEffect(() => {
    return subscribeReducedMotion(setLiveReduced);
  }, []);

  return liveReduced ?? latestReducedMotion ?? initialReduced;
}
