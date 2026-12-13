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

/**
 * Synchronous frame-0 Reduce Motion state (via Reanimated's `useReducedMotion`) combined with
 * live `AccessibilityInfo` updates when the user toggles Reduce Motion while the app is open.
 */
export function useMotionReduced(): boolean {
  const initialReduced = useSystemReducedMotion();
  const [liveReduced, setLiveReduced] = useState<boolean | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to OS reduce-motion toggles for live motion compliance
  useEffect(() => {
    const info = readOptionalExport(ReactNative, "AccessibilityInfo") as
      | {
          readonly addEventListener?: (
            eventName: "reduceMotionChanged",
            handler: (enabled: boolean) => void,
          ) => { readonly remove?: () => void };
        }
      | undefined;
    if (typeof info?.addEventListener !== "function") return;
    const subscription = info.addEventListener("reduceMotionChanged", (enabled) => {
      setLiveReduced(Boolean(enabled));
    });
    return () => {
      subscription?.remove?.();
    };
  }, []);

  return liveReduced ?? initialReduced;
}
